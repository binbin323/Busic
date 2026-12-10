use std::time::{Duration, Instant};

use busic_core::model::{
    LyricAlignment, LyricBottomControlStyle, LyricFontSize, LyricLine, find_active_line_index,
    format_duration_ms,
};
use egui::{
    Align, Align2, Color32, CornerRadius, Id, Layout, Margin, Pos2, Rect, RichText, ScrollArea,
    Sense, Stroke, Ui, pos2, vec2,
};

use crate::state::BusicState;
use crate::ui::components::{
    bold_label, connected_button_group, filled_pill_button, lerp_color, m3e_text_field,
    modal_bottom_sheet, paint_bold_text, paint_medium_text, toggle_switch, truncate_to_width,
};
use crate::ui::icons::{Icon, paint_icon};
use crate::ui::motion::{SpringSpec, animate_spring, smoothstep};
use crate::ui::shapes::{connected_segment_radius, paint_scallop, segmented_item_radius};
use crate::ui::theme::{
    BusicTheme, StageColors, font_bold, font_medium, font_regular, has_native_bold_cjk,
};

const LONG_PRESS_DURATION_S: f64 = 0.42;
const LONG_PRESS_MOVE_SLOP_DP: f32 = 14.0;

#[derive(Debug, Clone, Copy)]
struct LyricLongPressState {
    line_idx: usize,
    start_time: f64,
    origin: Pos2,
    triggered: bool,
}

pub fn show_lyrics_stage(ui: &mut Ui, state: &mut BusicState, theme: &BusicTheme) {
    let ctx = ui.ctx().clone();
    let sc = theme.stage_colors();
    let now_s = ctx.input(|i| i.time);
    let time_s = now_s as f32;
    let avail_w = ui.available_width().max(180.0);
    ui.spacing_mut().item_spacing.y = 0.0;

    // Ensure selection mode never persists when current lyrics are missing or instrumental
    let total_lines = state
        .current_lyrics
        .as_ref()
        .filter(|l| !l.is_pure_music)
        .map(|l| l.lines.len())
        .unwrap_or(0);
    if state.lyrics_selection_mode && total_lines == 0 {
        state.clear_lyrics_selection();
    }

    // Track pointer long-press across frames (works both while playing and while paused)
    let lp_id = Id::unique("busic_lyric_long_press");
    let mut lp_state = ctx.data(|d| d.get_temp::<Option<LyricLongPressState>>(lp_id).flatten());
    let (primary_down, primary_pressed, interact_pos) = ctx.input(|i| {
        (
            i.pointer.primary_down(),
            i.pointer.primary_pressed(),
            i.pointer.interact_pos(),
        )
    });

    let mut suppress_click_line: Option<usize> = None;
    if !primary_down {
        if let Some(lp) = lp_state.take() {
            if lp.triggered {
                suppress_click_line = Some(lp.line_idx);
            }
        }
    } else if let Some(mut lp) = lp_state {
        if interact_pos.is_some_and(|p| p.distance(lp.origin) > LONG_PRESS_MOVE_SLOP_DP) {
            lp_state = None;
        } else if !lp.triggered {
            if now_s - lp.start_time >= LONG_PRESS_DURATION_S {
                lp.triggered = true;
                if total_lines > 0 && lp.line_idx < total_lines {
                    state.lyrics_selection_mode = true;
                    state.lyrics_selected_indices.insert(lp.line_idx);
                    state.lyrics_auto_scroll = false;
                    state.lyrics_last_manual_scroll = None;
                }
                lp_state = Some(lp);
                ctx.request_repaint();
            } else {
                lp_state = Some(lp);
                ctx.request_repaint_after(Duration::from_millis(20));
            }
        }
    }

    let selection_mode = state.lyrics_selection_mode;
    let show_bottom_controls =
        state.settings.lyrics_settings.bottom_control_style == LyricBottomControlStyle::Full;
    let footer_h = if selection_mode {
        104.0
    } else if show_bottom_controls {
        126.0
    } else {
        44.0
    };
    let scroll_h = (ui.available_height() - footer_h).max(160.0);

    let offset_ms = state.current_lyric_offset_ms();
    let pos_ms = state.playback.position_ms + offset_ms;
    let main_pt = state.settings.lyrics_settings.font_size.main_pt();
    let sub_pt = state.settings.lyrics_settings.font_size.sub_pt();
    let centered = state.settings.lyrics_settings.alignment == LyricAlignment::Center;
    let karaoke = state.settings.lyrics_settings.enable_word_karaoke;
    let show_trans = state.lyrics_show_translation();
    let show_roma = state.lyrics_show_romaji();

    if !selection_mode
        && let Some(last) = state.lyrics_last_manual_scroll
        && last.elapsed() >= Duration::from_secs(4)
    {
        state.lyrics_auto_scroll = true;
        state.lyrics_last_manual_scroll = None;
    }

    let mut seek_request: Option<i64> = None;
    let mut toggle_select_idx: Option<usize> = None;
    let mut started_long_press: Option<LyricLongPressState> = None;
    let mut center_candidate: Option<(i64, f32)> = None;
    let scroll_vp_rect = Rect::from_min_size(ui.cursor().min, vec2(avail_w, scroll_h));

    ScrollArea::vertical()
        .id_salt("busic_lyrics_scroll")
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .max_height(scroll_h)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_width(avail_w);
            if state.lyrics_loading {
                ui.add_space(scroll_h * 0.34);
                ui.vertical_centered(|ui| {
                    let (dr, _) = ui.allocate_exact_size(vec2(60.0, 22.0), Sense::hover());
                    for i in 0..3 {
                        let lift = (time_s * 5.0 - i as f32 * 0.85).sin().max(0.0);
                        let cx = dr.center().x + (i as f32 - 1.0) * 16.0;
                        let cy = dr.center().y - lift * 5.0;
                        ui.painter().circle_filled(
                            pos2(cx, cy),
                            3.8 + lift * 1.2,
                            sc.ink.gamma_multiply(0.82),
                        );
                    }
                    ctx.request_repaint();
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new(state.t("正在加载歌词…", "Loading lyrics…"))
                            .size(14.5)
                            .color(sc.ink.gamma_multiply(0.72)),
                    );
                });
                return;
            }

            let Some(parsed) = state.current_lyrics.as_ref() else {
                ui.add_space(scroll_h * 0.24);
                ui.vertical_centered(|ui| {
                    let (sr, _) = ui.allocate_exact_size(vec2(76.0, 76.0), Sense::hover());
                    paint_scallop(
                        ui.painter(),
                        sr.center(),
                        35.0,
                        29.5,
                        12,
                        time_s * 0.18,
                        sc.pill_bg,
                    );
                    paint_icon(
                        ui.painter(),
                        sr.center(),
                        26.0,
                        Icon::Lyrics,
                        sc.ink.gamma_multiply(0.84),
                    );
                    ui.add_space(14.0);
                    bold_label(
                        ui,
                        state.t("暂无歌词", "No lyrics found"),
                        19.0,
                        sc.ink.gamma_multiply(0.90),
                    );
                    ui.add_space(14.0);
                    if filled_pill_button(
                        ui,
                        state.t("匹配歌词", "Match Lyrics"),
                        Some(Icon::Search),
                        sc.accent,
                        sc.on_accent,
                    )
                    .clicked()
                    {
                        if let Some(t) = &state.playback.current_track {
                            state.lyrics_search_query = format!("{} {}", t.title, t.artist);
                        }
                        state.show_lyrics_search_sheet = true;
                        state.trigger_lyrics_search();
                    }
                });
                return;
            };

            if parsed.is_pure_music {
                ui.add_space(scroll_h * 0.28);
                ui.vertical_centered(|ui| {
                    let (sr, _) = ui.allocate_exact_size(vec2(78.0, 78.0), Sense::hover());
                    paint_scallop(
                        ui.painter(),
                        sr.center(),
                        36.0,
                        30.5,
                        12,
                        if state.playback.is_playing {
                            time_s * 0.26
                        } else {
                            0.0
                        },
                        sc.pill_bg,
                    );
                    paint_icon(
                        ui.painter(),
                        sr.center(),
                        26.0,
                        Icon::MusicNote,
                        sc.ink.gamma_multiply(0.88),
                    );
                    ui.add_space(14.0);
                    bold_label(
                        ui,
                        state.t("纯音乐，请欣赏", "Instrumental"),
                        19.0,
                        sc.ink.gamma_multiply(0.88),
                    );
                });
                return;
            }

            let raw_active = find_active_line_index(&parsed.lines, pos_ms);
            let active_idx = if raw_active >= 0 {
                Some(raw_active as usize)
            } else {
                None
            };

            ui.add_space(if selection_mode {
                16.0
            } else {
                scroll_h * 0.28
            });

            // Intro instrumental interlude 3-dot breather before first vocal line
            if !selection_mode
                && active_idx.is_none()
                && let Some(first) = parsed.lines.first()
                && first.start_ms > 2200
                && pos_ms < first.start_ms
            {
                let frac = (pos_ms.max(0) as f32 / first.start_ms.max(1) as f32).clamp(0.0, 1.0);
                paint_interlude_dots(
                    ui,
                    avail_w,
                    centered,
                    frac,
                    time_s,
                    state.playback.is_playing,
                    sc.ink,
                );
                ui.add_space(14.0);
            }

            let vp = ui.clip_rect();
            let vp_cy = vp.center().y;

            for (idx, line) in parsed.lines.iter().enumerate() {
                let is_active = active_idx == Some(idx);
                let dist = active_idx.map(|a| a.abs_diff(idx)).unwrap_or(2);
                let is_selected = selection_mode && state.lyrics_selected_indices.contains(&idx);
                let hold_progress = match lp_state {
                    Some(lp) if !lp.triggered && lp.line_idx == idx => {
                        ((now_s - lp.start_time - 0.08) / (LONG_PRESS_DURATION_S - 0.08))
                            .clamp(0.0, 1.0) as f32
                    }
                    _ => 0.0,
                };

                let line_resp = paint_lyric_line(
                    ui,
                    vp,
                    line,
                    pos_ms,
                    is_active,
                    dist,
                    main_pt,
                    sub_pt,
                    centered,
                    karaoke && !selection_mode,
                    show_trans,
                    show_roma,
                    selection_mode,
                    is_selected,
                    hold_progress,
                    avail_w,
                    &sc,
                );

                // Begin long-press tracking on initial touch-down inside the visible scroll viewport
                if !selection_mode
                    && primary_pressed
                    && let Some(pos) = interact_pos
                    && scroll_vp_rect.contains(pos)
                    && line_resp.rect.contains(pos)
                {
                    started_long_press = Some(LyricLongPressState {
                        line_idx: idx,
                        start_time: now_s,
                        origin: pos,
                        triggered: false,
                    });
                }

                // Track closest line to viewport center for manual-scroll seek ruler
                if !selection_mode {
                    let d_cy = (line_resp.rect.center().y - vp_cy).abs();
                    if center_candidate.is_none_or(|(_, best)| d_cy < best) {
                        center_candidate = Some(((line.start_ms - offset_ms).max(0), d_cy));
                    }
                }

                if line_resp.clicked() && suppress_click_line != Some(idx) {
                    if selection_mode {
                        toggle_select_idx = Some(idx);
                    } else {
                        seek_request = Some((line.start_ms - offset_ms).max(0));
                    }
                }
                if !selection_mode && is_active && state.lyrics_auto_scroll {
                    line_resp.scroll_to_me(Some(Align::Center));
                }

                // Instrumental bridge 3-dot breather between long silent gaps
                if !selection_mode
                    && is_active
                    && let Some(next_line) = parsed.lines.get(idx + 1)
                {
                    let cur_end = if line.end_ms > line.start_ms {
                        line.end_ms
                    } else {
                        line.start_ms + 3000
                    };
                    let gap = next_line.start_ms - cur_end;
                    if gap >= 4500 && pos_ms > cur_end + 350 && pos_ms < next_line.start_ms {
                        let frac = ((pos_ms - cur_end) as f32 / gap.max(1) as f32).clamp(0.0, 1.0);
                        ui.add_space(8.0);
                        paint_interlude_dots(
                            ui,
                            avail_w,
                            centered,
                            frac,
                            time_s,
                            state.playback.is_playing,
                            sc.ink,
                        );
                    }
                }

                ui.add_space(if selection_mode { 10.0 } else { 18.0 });
            }

            if !selection_mode && !parsed.credits.is_empty() {
                ui.add_space(14.0);
                for credit in &parsed.credits {
                    let (cr, _) = ui.allocate_exact_size(vec2(avail_w, 18.0), Sense::hover());
                    let edge = lyric_edge_fade(cr.center().y, vp);
                    if edge > 0.02 {
                        ui.painter().text(
                            cr.center(),
                            Align2::CENTER_CENTER,
                            credit,
                            font_regular(12.0),
                            sc.ink.gamma_multiply(0.45 * edge),
                        );
                    }
                }
            }

            ui.add_space(if selection_mode {
                28.0
            } else {
                scroll_h * 0.38
            });
        });

    if let Some(new_lp) = started_long_press {
        lp_state = Some(new_lp);
        ctx.request_repaint_after(Duration::from_millis(20));
    }
    ctx.data_mut(|d| d.insert_temp(lp_id, lp_state));

    if let Some(idx) = toggle_select_idx {
        if !state.lyrics_selected_indices.remove(&idx) {
            state.lyrics_selected_indices.insert(idx);
        }
    }

    // Manual-scroll center seek guide hairline + timestamp jump pill (normal mode only)
    if !selection_mode
        && !state.lyrics_auto_scroll
        && let Some((target_ms, _)) = center_candidate
    {
        let cy = scroll_vp_rect.center().y;
        let lbl = format_duration_ms(target_ms);
        let pill_w = 72.0;
        let pill_rect = Rect::from_center_size(
            pos2(scroll_vp_rect.right() - pill_w * 0.5, cy),
            vec2(pill_w, 26.0),
        );
        ui.painter().line_segment(
            [
                pos2(scroll_vp_rect.left(), cy),
                pos2((pill_rect.left() - 10.0).max(scroll_vp_rect.left()), cy),
            ],
            Stroke::new(0.8, sc.hairline),
        );
        let p_resp = ui.interact(
            pill_rect,
            Id::unique("lyrics_center_seek_pill"),
            Sense::click(),
        );
        ui.painter()
            .rect_filled(pill_rect, CornerRadius::same(13), sc.accent);
        paint_icon(
            ui.painter(),
            pos2(pill_rect.left() + 13.0, cy),
            10.5,
            Icon::Play,
            sc.on_accent,
        );
        paint_bold_text(
            ui.painter(),
            pos2(pill_rect.left() + 23.0, cy),
            Align2::LEFT_CENTER,
            &lbl,
            11.2,
            sc.on_accent,
        );
        if p_resp.clicked() {
            seek_request = Some(target_ms);
        }
    }

    if let Some(ms) = seek_request {
        state.engine.seek_to(ms);
        state.lyrics_auto_scroll = true;
        state.lyrics_last_manual_scroll = None;
    }

    if !selection_mode
        && ui.input(|i| {
            i.pointer.any_down()
                && i.pointer.delta().y.abs() > 3.0
                && i.pointer
                    .interact_pos()
                    .is_some_and(|p| scroll_vp_rect.contains(p))
        })
    {
        state.lyrics_auto_scroll = false;
        state.lyrics_last_manual_scroll = Some(Instant::now());
    }

    ui.add_space(8.0);

    let has_trans = state
        .current_lyrics
        .as_ref()
        .map(|l| l.has_translation)
        .unwrap_or(false);
    let has_roma = state
        .current_lyrics
        .as_ref()
        .map(|l| l.has_romaji)
        .unwrap_or(false);

    // ===== Selection Mode Contextual Multi-Select Action Bar =====
    if state.lyrics_selection_mode {
        let selected_count = state.lyrics_selected_indices.len();
        let all_selected = total_lines > 0 && selected_count >= total_lines;

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;

            // Cancel selection pill
            let cancel_lbl = state.t("取消", "Cancel");
            if lyrics_pill_chip(ui, cancel_lbl, false, &sc).clicked() {
                state.clear_lyrics_selection();
            }

            ui.add_space(2.0);
            let count_txt = if state.is_zh() {
                format!("已选 {selected_count} 句")
            } else {
                format!("{selected_count} selected")
            };
            bold_label(ui, &count_txt, 13.2, sc.ink);

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;

                let sel_all_lbl = if all_selected {
                    state.t("取消全选", "Clear")
                } else {
                    state.t("全选", "All")
                };
                if lyrics_pill_chip(ui, sel_all_lbl, all_selected, &sc).clicked() {
                    if all_selected {
                        state.lyrics_selected_indices.clear();
                    } else {
                        state.lyrics_selected_indices = (0..total_lines).collect();
                    }
                }

                if has_roma && lyrics_pill_chip(ui, "音", show_roma, &sc).clicked() {
                    state.toggle_lyrics_romaji();
                }

                if has_trans && lyrics_pill_chip(ui, "译", show_trans, &sc).clicked() {
                    state.toggle_lyrics_translation();
                }
            });
        });

        ui.add_space(12.0);

        let (cta_slot, cta_resp) = ui.allocate_exact_size(
            vec2(avail_w, 46.0),
            if selected_count > 0 {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        let cta_sc = animate_spring(
            &ctx,
            Id::unique("lyrics_sel_copy_sc"),
            if selected_count > 0 && cta_resp.is_pointer_button_down_on() {
                0.96
            } else {
                1.0
            },
            SpringSpec::FAST_SPATIAL,
        );
        let cta_rect = Rect::from_center_size(cta_slot.center(), cta_slot.size() * cta_sc);
        let (cta_bg, cta_fg) = if selected_count > 0 {
            (sc.accent, sc.on_accent)
        } else {
            (sc.pill_bg, sc.ink.gamma_multiply(0.52))
        };
        ui.painter()
            .rect_filled(cta_rect, CornerRadius::same(23), cta_bg);

        let cta_lbl = if selected_count > 0 {
            if state.is_zh() {
                format!("复制所选歌词 ({selected_count})")
            } else {
                format!("Copy Selected ({selected_count})")
            }
        } else {
            state.t("点选歌词进行多选复制", "Tap lines to select").to_string()
        };
        let galley = ui
            .painter()
            .layout_no_wrap(cta_lbl.clone(), font_bold(14.0), cta_fg);
        let icon_span = if selected_count > 0 { 22.0 } else { 0.0 };
        let start_x = cta_rect.center().x - (galley.size().x + icon_span) * 0.5;
        if selected_count > 0 {
            paint_icon(
                ui.painter(),
                pos2(start_x + 7.5, cta_rect.center().y),
                15.0 * cta_sc,
                Icon::Copy,
                cta_fg,
            );
            paint_bold_text(
                ui.painter(),
                pos2(start_x + 22.0, cta_rect.center().y),
                Align2::LEFT_CENTER,
                &cta_lbl,
                14.0,
                cta_fg,
            );
        } else {
            paint_medium_text(
                ui.painter(),
                cta_rect.center(),
                Align2::CENTER_CENTER,
                &cta_lbl,
                13.5,
                cta_fg,
            );
        }

        if selected_count > 0 && cta_resp.clicked() {
            if let Some(parsed) = &state.current_lyrics {
                let indices: Vec<usize> = state.lyrics_selected_indices.iter().copied().collect();
                let copied = parsed.to_copyable_text_for_indices(
                    &indices,
                    state.settings.lyrics_settings.secondary_mode,
                );
                if !copied.trim().is_empty() {
                    state.platform.copy_to_clipboard(&copied);
                    ctx.copy_text(copied);
                    let msg = if state.is_zh() {
                        format!("已复制 {} 句歌词", indices.len())
                    } else {
                        format!("Copied {} lyric lines", indices.len())
                    };
                    state.show_toast(msg);
                }
            }
            state.clear_lyrics_selection();
        }
        return;
    }

    // ===== Clean Borderless Lyrics Pill Toolbar (Copy & Stems removed) =====
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;

        if has_trans && lyrics_pill_chip(ui, "译", show_trans, &sc).clicked() {
            state.toggle_lyrics_translation();
        }
        if has_roma && lyrics_pill_chip(ui, "音", show_roma, &sc).clicked() {
            state.toggle_lyrics_romaji();
        }

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;

            if lyrics_pill_chip(ui, "Aa", false, &sc).clicked() {
                state.show_lyrics_settings_sheet = true;
            }

            if lyrics_pill_chip(ui, state.t("匹配", "Match"), false, &sc).clicked() {
                if let Some(t) = &state.playback.current_track {
                    state.lyrics_search_query = format!("{} {}", t.title, t.artist);
                }
                state.show_lyrics_search_sheet = true;
                state.trigger_lyrics_search();
            }
        });
    });

    // ===== Compact Slim Playback Strip (Full mode) =====
    if show_bottom_controls {
        ui.add_space(10.0);

        let dur_ms = state
            .playback
            .duration_ms
            .max(
                state
                    .playback
                    .current_track
                    .as_ref()
                    .map(|t| t.duration_ms)
                    .unwrap_or(0),
            )
            .max(1);
        let (p_bar_r, p_bar_resp) =
            ui.allocate_exact_size(vec2(avail_w, 14.0), Sense::click_and_drag());
        if p_bar_resp.dragged() || p_bar_resp.clicked() {
            if let Some(p) = p_bar_resp.interact_pointer_pos() {
                let f = ((p.x - p_bar_r.left()) / p_bar_r.width().max(1.0)).clamp(0.0, 1.0);
                let target = (f * dur_ms as f32).round() as i64;
                if p_bar_resp.clicked() {
                    state.seek_drag_ms = None;
                    state.engine.seek_to(target);
                } else {
                    state.seek_drag_ms = Some(target);
                }
            }
        }
        if p_bar_resp.drag_stopped() {
            if let Some(target) = state.seek_drag_ms.take() {
                state.engine.seek_to(target);
            }
        }

        let display_pos = state
            .seek_drag_ms
            .unwrap_or(state.playback.position_ms)
            .max(0);
        let frac = (display_pos as f32 / dur_ms as f32).clamp(0.0, 1.0);
        let track_h = 3.2;
        let track_r = Rect::from_center_size(p_bar_r.center(), vec2(avail_w, track_h));
        ui.painter()
            .rect_filled(track_r, CornerRadius::same(2), sc.wave_unplayed);
        let fill_w = (avail_w * frac).max(if frac > 0.002 { 3.0 } else { 0.0 });
        if fill_w > 0.5 {
            ui.painter().rect_filled(
                Rect::from_min_size(track_r.min, vec2(fill_w, track_h)),
                CornerRadius::same(2),
                sc.accent,
            );
        }

        ui.add_space(4.0);
        let (row_r, _) = ui.allocate_exact_size(vec2(avail_w, 46.0), Sense::hover());
        let cy = row_r.center().y;

        // Flanking monospace timestamps
        ui.painter().text(
            pos2(row_r.left(), cy),
            Align2::LEFT_CENTER,
            format_duration_ms(display_pos),
            egui::FontId::monospace(11.5),
            sc.ink.gamma_multiply(0.68),
        );
        ui.painter().text(
            pos2(row_r.right(), cy),
            Align2::RIGHT_CENTER,
            format_duration_ms(dur_ms),
            egui::FontId::monospace(11.5),
            sc.ink.gamma_multiply(0.68),
        );

        // Centered Prev | Morphing Play/Pause Pill | Next
        let cx = row_r.center().x;
        let prev_r = Rect::from_center_size(pos2(cx - 64.0, cy), vec2(40.0, 40.0));
        let prev_resp = ui.interact(prev_r, Id::unique("lyrics_prev"), Sense::click());
        let psc = animate_spring(
            &ctx,
            Id::unique("lyrics_prev_sc"),
            if prev_resp.is_pointer_button_down_on() {
                0.88
            } else {
                1.0
            },
            SpringSpec::FAST_SPATIAL,
        );
        paint_icon(
            ui.painter(),
            prev_r.center(),
            20.0 * psc,
            Icon::Prev,
            sc.ink.gamma_multiply(0.88),
        );
        if prev_resp.clicked() {
            state.engine.skip_previous();
        }

        let fab_r = Rect::from_center_size(pos2(cx, cy), vec2(58.0, 44.0));
        let fab_resp = ui.interact(fab_r, Id::unique("lyrics_play_fab"), Sense::click());
        let fm = animate_spring(
            &ctx,
            Id::unique("lyrics_fab_morph"),
            if state.playback.is_playing { 1.0 } else { 0.0 },
            SpringSpec::DEFAULT_SPATIAL,
        )
        .clamp(0.0, 1.0);
        let fsc = animate_spring(
            &ctx,
            Id::unique("lyrics_fab_sc"),
            if fab_resp.is_pointer_button_down_on() {
                0.90
            } else {
                1.0
            },
            SpringSpec::FAST_SPATIAL,
        );
        let fdraw = Rect::from_center_size(fab_r.center(), fab_r.size() * fsc);
        let fr = egui::lerp(22.0f32..=15.0f32, fm).round() as u8;
        ui.painter()
            .rect_filled(fdraw, CornerRadius::same(fr), sc.accent);
        paint_icon(
            ui.painter(),
            fdraw.center(),
            19.0 * fsc,
            if state.playback.is_playing {
                Icon::Pause
            } else {
                Icon::Play
            },
            sc.on_accent,
        );
        if fab_resp.clicked() {
            state.engine.toggle_play_pause();
        }

        let next_r = Rect::from_center_size(pos2(cx + 64.0, cy), vec2(40.0, 40.0));
        let next_resp = ui.interact(next_r, Id::unique("lyrics_next"), Sense::click());
        let nsc = animate_spring(
            &ctx,
            Id::unique("lyrics_next_sc"),
            if next_resp.is_pointer_button_down_on() {
                0.88
            } else {
                1.0
            },
            SpringSpec::FAST_SPATIAL,
        );
        paint_icon(
            ui.painter(),
            next_r.center(),
            20.0 * nsc,
            Icon::Next,
            sc.ink.gamma_multiply(0.88),
        );
        if next_resp.clicked() {
            state.engine.skip_next();
        }
    }
}

#[inline]
fn lyric_edge_fade(cy: f32, vp: Rect) -> f32 {
    let top_f = smoothstep(0.0, 46.0, cy - vp.top());
    let bot_f = smoothstep(0.0, 56.0, vp.bottom() - cy);
    top_f * bot_f
}

fn paint_interlude_dots(
    ui: &mut Ui,
    avail_w: f32,
    centered: bool,
    progress: f32,
    time_s: f32,
    playing: bool,
    ink: Color32,
) {
    let (r, _) = ui.allocate_exact_size(vec2(avail_w, 16.0), Sense::hover());
    let start_x = if centered {
        r.center().x - 16.0
    } else {
        r.left() + 6.0
    };
    let cy = r.center().y;
    for i in 0..3 {
        let seg_start = i as f32 / 3.0;
        let fill = ((progress - seg_start) * 3.0).clamp(0.0, 1.0);
        let pulse = if playing {
            0.5 + 0.5 * (time_s * 3.4 - i as f32 * 0.9).sin()
        } else {
            0.3
        };
        let alpha = (0.28 + 0.52 * fill + 0.20 * pulse).clamp(0.0, 1.0);
        let rad = 3.2 + 1.0 * fill + 0.4 * pulse;
        ui.painter()
            .circle_filled(pos2(start_x + i as f32 * 14.0, cy), rad, ink.gamma_multiply(alpha));
    }
}

fn measure_sub_lines_height(
    painter: &egui::Painter,
    line: &LyricLine,
    show_trans: bool,
    show_roma: bool,
    sub_pt: f32,
    content_w: f32,
) -> f32 {
    let mut total_h = 0.0f32;
    if let Some(bg) = line.background_line.as_deref() {
        let g = painter.layout(
            format!("({})", bg.text),
            font_regular((sub_pt - 1.0).max(11.0)),
            Color32::WHITE,
            content_w,
        );
        total_h += g.size().y + 4.0;
    }
    if show_roma
        && let Some(r) = line.romaji.as_deref().filter(|s| !s.trim().is_empty())
    {
        let g = painter.layout(
            r.to_string(),
            font_regular((sub_pt - 1.5).max(11.5)),
            Color32::WHITE,
            content_w,
        );
        total_h += g.size().y + 4.0;
    }
    if show_trans
        && let Some(t) = line.translation.as_deref().filter(|s| !s.trim().is_empty())
    {
        let g = painter.layout(t.to_string(), font_medium(sub_pt), Color32::WHITE, content_w);
        total_h += g.size().y + 4.0;
    }
    total_h
}

#[allow(clippy::too_many_arguments)]
fn paint_lyric_line(
    ui: &mut Ui,
    vp: Rect,
    line: &LyricLine,
    pos_ms: i64,
    is_active: bool,
    distance: usize,
    main_pt: f32,
    sub_pt: f32,
    centered: bool,
    karaoke: bool,
    show_trans: bool,
    show_roma: bool,
    selection_mode: bool,
    is_selected: bool,
    hold_progress: f32,
    avail_w: f32,
    sc: &StageColors,
) -> egui::Response {
    let base_size = if selection_mode {
        (main_pt - 3.0).clamp(17.5, 22.0)
    } else if line.is_background {
        sub_pt
    } else if is_active {
        main_pt + 2.5
    } else if distance == 1 {
        (main_pt - 3.5).max(17.0)
    } else {
        (main_pt - 5.0).max(16.0)
    };
    let effective_centered = centered && !selection_mode;
    let secondary_align = !selection_mode && !centered && line.is_duet;

    // Pure depth-of-field opacity falloff in normal mode; clear scannable readability in selection mode
    let base_alpha: f32 = if selection_mode {
        if is_selected {
            1.0
        } else if is_active {
            0.84
        } else {
            0.62
        }
    } else if is_active {
        0.40
    } else {
        match distance {
            1 => 0.52,
            2 => 0.34,
            _ => 0.22,
        }
    };

    let sel_pad_x = if selection_mode { 10.0 } else { 2.0 };
    let sel_pad_y = if selection_mode { 8.0 } else { 2.0 };
    let checkbox_reserve = if selection_mode { 30.0 } else { 0.0 };
    let content_w = (avail_w - sel_pad_x * 2.0 - checkbox_reserve).max(80.0);

    let sub_h =
        measure_sub_lines_height(ui.painter(), line, show_trans, show_roma, sub_pt, content_w);
    let extra_h = if sub_h > 0.0 { sub_h + 2.0 } else { 0.0 };

    if is_active && karaoke && !line.words.is_empty() {
        let font = font_bold(base_size);
        let mut rows: Vec<Vec<(String, f32, f32)>> = vec![Vec::new()];
        let mut row_w = 0.0f32;
        for word in &line.words {
            let w_galley = ui
                .painter()
                .layout_no_wrap(word.text.clone(), font.clone(), Color32::WHITE);
            let ww = w_galley.size().x;
            if row_w > 0.0 && row_w + ww > content_w - 4.0 {
                rows.push(Vec::new());
                row_w = 0.0;
            }
            let prog = if pos_ms <= word.start_ms {
                0.0
            } else if word.duration_ms <= 0 || pos_ms >= word.start_ms + word.duration_ms {
                1.0
            } else {
                (pos_ms - word.start_ms) as f32 / word.duration_ms as f32
            };
            rows.last_mut().unwrap().push((word.text.clone(), ww, prog));
            row_w += ww;
        }

        let line_h = base_size * 1.32;
        let main_h = rows.len() as f32 * line_h;
        let (rect, resp) = ui.allocate_exact_size(
            vec2(avail_w, (main_h + extra_h + sel_pad_y * 2.0 + 2.0).max(32.0)),
            Sense::click(),
        );
        let edge = lyric_edge_fade(rect.center().y, vp);
        if edge <= 0.01 {
            return resp;
        }

        if hold_progress > 0.01 {
            ui.painter().rect_filled(
                rect.expand2(vec2(4.0, 2.0)),
                CornerRadius::same(16),
                Color32::from_rgba_unmultiplied(
                    sc.ink.r(),
                    sc.ink.g(),
                    sc.ink.b(),
                    (hold_progress * 32.0 * edge) as u8,
                ),
            );
        }

        let painter = ui.painter();
        let dim_color = sc.ink.gamma_multiply(base_alpha * edge);
        let bright_color = sc.ink.gamma_multiply(edge);
        let inner = rect.shrink2(vec2(sel_pad_x, sel_pad_y));
        let mut y = inner.top();
        let faux_bold = !has_native_bold_cjk();

        for row in rows {
            let total_w: f32 = row.iter().map(|(_, w, _)| *w).sum();
            let mut x = if effective_centered {
                inner.center().x - total_w * 0.5
            } else if secondary_align {
                inner.right() - total_w
            } else {
                inner.left()
            };
            for (text, ww, prog) in row {
                let lift_y = -1.4 * smoothstep(0.0, 0.5, prog);
                let g_dim = painter.layout_no_wrap(text.clone(), font.clone(), dim_color);
                painter.galley(pos2(x, y + lift_y), g_dim, dim_color);
                if prog > 0.001 {
                    let clip = Rect::from_min_size(
                        pos2(x, y + lift_y - 3.0),
                        vec2(ww * prog + 1.5, line_h + 6.0),
                    );
                    let cp = painter.with_clip_rect(clip);
                    if faux_bold && !text.is_ascii() {
                        let g2 = cp.layout_no_wrap(
                            text.clone(),
                            font.clone(),
                            bright_color.gamma_multiply(0.88),
                        );
                        cp.galley(pos2(x + 0.52, y + lift_y), g2, bright_color);
                    }
                    let g_hi = cp.layout_no_wrap(text, font.clone(), bright_color);
                    cp.galley(pos2(x, y + lift_y), g_hi, bright_color);
                }
                x += ww;
            }
            y += line_h;
        }
        paint_sub_lines(
            ui.painter(),
            inner,
            y + 2.0,
            line,
            show_trans,
            show_roma,
            sub_pt,
            content_w,
            effective_centered,
            secondary_align,
            true,
            false,
            edge,
            sc,
        );
        return resp;
    }

    let font = if is_active || is_selected {
        font_bold(base_size)
    } else {
        font_medium(base_size)
    };
    let probe_galley = ui
        .painter()
        .layout(line.text.clone(), font.clone(), sc.ink, content_w);
    let main_h = probe_galley.size().y;

    let (rect, resp) = ui.allocate_exact_size(
        vec2(avail_w, (main_h + extra_h + sel_pad_y * 2.0 + 2.0).max(32.0)),
        Sense::click(),
    );
    let edge = if selection_mode {
        smoothstep(0.0, 26.0, rect.center().y - vp.top())
            * smoothstep(0.0, 32.0, vp.bottom() - rect.center().y)
    } else {
        lyric_edge_fade(rect.center().y, vp)
    };
    if edge <= 0.01 {
        return resp;
    }

    // Selection card or long-press charging highlight
    if selection_mode {
        if is_selected {
            ui.painter().rect_filled(
                rect,
                CornerRadius::same(16),
                sc.accent.gamma_multiply((if sc.dark { 0.24 } else { 0.14 }) * edge),
            );
            ui.painter().rect_stroke(
                rect,
                CornerRadius::same(16),
                Stroke::new(1.2, sc.accent.gamma_multiply(0.68 * edge)),
                egui::StrokeKind::Inside,
            );
        } else if resp.is_pointer_button_down_on() || resp.hovered() {
            ui.painter().rect_filled(
                rect,
                CornerRadius::same(16),
                sc.pill_hover.gamma_multiply(edge),
            );
        }

        // Leading circular MD3E selection checkbox
        let cb_center = pos2(rect.left() + 18.0, rect.top() + sel_pad_y + base_size * 0.56);
        if is_selected {
            ui.painter()
                .circle_filled(cb_center, 10.0, sc.accent.gamma_multiply(edge));
            paint_icon(
                ui.painter(),
                cb_center,
                12.0,
                Icon::Check,
                sc.on_accent.gamma_multiply(edge),
            );
        } else {
            ui.painter().circle_stroke(
                cb_center,
                9.5,
                Stroke::new(1.6, sc.ink.gamma_multiply(0.46 * edge)),
            );
        }
    } else if hold_progress > 0.01 {
        ui.painter().rect_filled(
            rect.expand2(vec2(4.0, 2.0)),
            CornerRadius::same(16),
            Color32::from_rgba_unmultiplied(
                sc.ink.r(),
                sc.ink.g(),
                sc.ink.b(),
                (hold_progress * 32.0 * edge) as u8,
            ),
        );
    }

    let text_color = if is_active && !selection_mode {
        sc.ink.gamma_multiply(edge)
    } else {
        sc.ink.gamma_multiply(base_alpha * edge)
    };
    let galley = ui
        .painter()
        .layout(line.text.clone(), font.clone(), text_color, content_w);

    let text_rect = Rect::from_min_max(
        pos2(rect.left() + sel_pad_x + checkbox_reserve, rect.top() + sel_pad_y),
        pos2(rect.right() - sel_pad_x, rect.bottom() - sel_pad_y),
    );
    let x = if effective_centered {
        text_rect.center().x - galley.size().x * 0.5
    } else if secondary_align {
        text_rect.right() - galley.size().x
    } else {
        text_rect.left()
    };
    if (is_active || is_selected) && !has_native_bold_cjk() && !line.text.is_ascii() {
        let g2 = ui.painter().layout(
            line.text.clone(),
            font,
            text_color.gamma_multiply(0.88),
            content_w,
        );
        ui.painter()
            .galley(pos2(x + 0.52, text_rect.top()), g2, text_color);
    }
    ui.painter().galley(pos2(x, text_rect.top()), galley, text_color);
    paint_sub_lines(
        ui.painter(),
        text_rect,
        text_rect.top() + main_h + 4.0,
        line,
        show_trans,
        show_roma,
        sub_pt,
        content_w,
        effective_centered,
        secondary_align,
        is_active || is_selected,
        selection_mode,
        edge,
        sc,
    );
    resp
}

#[allow(clippy::too_many_arguments)]
fn paint_sub_lines(
    painter: &egui::Painter,
    rect: Rect,
    mut y: f32,
    line: &LyricLine,
    show_trans: bool,
    show_roma: bool,
    sub_pt: f32,
    content_w: f32,
    centered: bool,
    secondary_align: bool,
    emphasized: bool,
    selection_mode: bool,
    edge_fade: f32,
    sc: &StageColors,
) {
    let place_x = |w: f32| -> f32 {
        if centered {
            rect.center().x - w * 0.5
        } else if secondary_align {
            rect.right() - w
        } else {
            rect.left()
        }
    };

    if let Some(bg) = line.background_line.as_deref() {
        let c = sc.ink.gamma_multiply((if emphasized { 0.68 } else { 0.30 }) * edge_fade);
        let g = painter.layout(
            format!("({})", bg.text),
            font_regular((sub_pt - 1.0).max(11.0)),
            c,
            content_w,
        );
        let h = g.size().y;
        painter.galley(pos2(place_x(g.size().x), y), g, c);
        y += h + 4.0;
    }

    // Phonetic / Romaji (`音`): lighter airy tone to clearly distinguish from Translation
    if show_roma {
        if let Some(roma) = line.romaji.as_deref().filter(|s| !s.trim().is_empty()) {
            let roma_alpha = if emphasized {
                0.76
            } else if selection_mode {
                0.52
            } else {
                0.34
            };
            let c = sc.ink.gamma_multiply(roma_alpha * edge_fade);
            let g = painter.layout(
                roma.to_string(),
                font_regular((sub_pt - 1.5).max(11.5)),
                c,
                content_w,
            );
            let h = g.size().y;
            painter.galley(pos2(place_x(g.size().x), y), g, c);
            y += h + 4.0;
        }
    }

    // Semantic Translation (`译`): crisp medium weight with adaptive accent tint when active
    if show_trans {
        if let Some(trans) = line.translation.as_deref().filter(|s| !s.trim().is_empty()) {
            let c = if emphasized {
                sc.accent.gamma_multiply(0.95 * edge_fade)
            } else if selection_mode {
                sc.ink.gamma_multiply(0.58 * edge_fade)
            } else {
                sc.ink.gamma_multiply(0.42 * edge_fade)
            };
            let g = painter.layout(trans.to_string(), font_medium(sub_pt), c, content_w);
            painter.galley(pos2(place_x(g.size().x), y), g, c);
        }
    }
}

fn lyrics_pill_chip(ui: &mut Ui, text: &str, active: bool, sc: &StageColors) -> egui::Response {
    let bg = if active { sc.accent } else { sc.pill_bg };
    let fg = if active { sc.on_accent } else { sc.ink };
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), font_medium(12.2), fg);
    let w = (galley.size().x + 22.0).clamp(38.0, 96.0);
    let (r, resp) = ui.allocate_exact_size(vec2(w, 30.0), Sense::click());
    ui.painter().rect_filled(r, CornerRadius::same(15), bg);
    paint_medium_text(
        ui.painter(),
        r.center(),
        Align2::CENTER_CENTER,
        text,
        12.2,
        fg,
    );
    resp
}

pub fn show_lyrics_settings_sheet(
    ctx: &egui::Context,
    state: &mut BusicState,
    theme: &BusicTheme,
) {
    let title = state.t("歌词设置", "Lyrics Settings").to_string();
    let cur_offset = state.current_lyric_offset_ms();
    let dismissed = modal_bottom_sheet(
        ctx,
        "lyrics_settings_sheet",
        &title,
        0.74,
        theme,
        state.insets.bottom,
        |ui| {
            let sheet_inner_w = ui.available_width().max(160.0);
            ui.spacing_mut().item_spacing.y = 3.0;

            // Card 0: Timing Offset (adaptive 5-segment connected control — never overflows narrow phones)
            egui::Frame::new()
                .fill(theme.surface_container)
                .corner_radius(segmented_item_radius(0, 4, 22, 6))
                .inner_margin(Margin::same(14))
                .show(ui, |ui| {
                    let card_w = (sheet_inner_w - 28.0).max(120.0);
                    ui.set_width(card_w);
                    ui.set_max_width(card_w);

                    let (hdr_r, _) = ui.allocate_exact_size(vec2(card_w, 24.0), Sense::hover());
                    paint_bold_text(
                        ui.painter(),
                        pos2(hdr_r.left(), hdr_r.center().y),
                        Align2::LEFT_CENTER,
                        state.t("时间偏移", "Timing Offset"),
                        14.0,
                        theme.on_surface,
                    );
                    let off_badge = format!("{:+.1}s", cur_offset as f32 / 1000.0);
                    let badge_bg = if cur_offset != 0 {
                        theme.primary_container
                    } else {
                        theme.surface_container_high
                    };
                    let badge_fg = if cur_offset != 0 {
                        theme.on_primary_container
                    } else {
                        theme.on_surface_variant
                    };
                    let bg_g = ui.painter().layout_no_wrap(
                        off_badge.clone(),
                        egui::FontId::monospace(11.8),
                        badge_fg,
                    );
                    let bw = (bg_g.size().x + 14.0).max(46.0);
                    let br = Rect::from_center_size(
                        pos2(hdr_r.right() - bw * 0.5, hdr_r.center().y),
                        vec2(bw, 22.0),
                    );
                    ui.painter()
                        .rect_filled(br, CornerRadius::same(11), badge_bg);
                    ui.painter().text(
                        br.center(),
                        Align2::CENTER_CENTER,
                        off_badge,
                        egui::FontId::monospace(11.8),
                        badge_fg,
                    );

                    ui.add_space(10.0);

                    let steps: [(&str, i64); 5] = [
                        ("-0.5s", -500),
                        ("-0.1s", -100),
                        ("0s", 0),
                        ("+0.1s", 100),
                        ("+0.5s", 500),
                    ];
                    let gap = 3.0;
                    let seg_h = 38.0;
                    let (grp_r, _) = ui.allocate_exact_size(vec2(card_w, seg_h), Sense::hover());
                    let seg_w = ((card_w - gap * 4.0) / 5.0).max(32.0);
                    for (i, (lbl, delta)) in steps.into_iter().enumerate() {
                        let sr = Rect::from_min_size(
                            pos2(grp_r.left() + i as f32 * (seg_w + gap), grp_r.top()),
                            vec2(seg_w, seg_h),
                        );
                        let resp =
                            ui.interact(sr, Id::unique(("lyr_off_seg", i)), Sense::click());
                        let is_zero_active = delta == 0 && cur_offset == 0;
                        let m = animate_spring(
                            ctx,
                            Id::unique(("lyr_off_m", i)),
                            if is_zero_active { 1.0 } else { 0.0 },
                            SpringSpec::FAST_SPATIAL,
                        )
                        .clamp(0.0, 1.0);
                        let sc = animate_spring(
                            ctx,
                            Id::unique(("lyr_off_sc", i)),
                            if resp.is_pointer_button_down_on() {
                                0.94
                            } else {
                                1.0
                            },
                            SpringSpec::FAST_SPATIAL,
                        );
                        let draw_r = Rect::from_center_size(sr.center(), sr.size() * sc);
                        let bg = lerp_color(theme.surface_container_high, theme.primary_container, m);
                        let fg = lerp_color(theme.on_surface_variant, theme.on_primary_container, m);
                        let rad = connected_segment_radius(i, 5, m, 19.0, 6.0);
                        ui.painter().rect_filled(draw_r, rad, bg);
                        if is_zero_active {
                            paint_bold_text(
                                ui.painter(),
                                draw_r.center(),
                                Align2::CENTER_CENTER,
                                lbl,
                                12.2,
                                fg,
                            );
                        } else {
                            paint_medium_text(
                                ui.painter(),
                                draw_r.center(),
                                Align2::CENTER_CENTER,
                                lbl,
                                12.2,
                                fg,
                            );
                        }
                        if resp.clicked() {
                            if delta == 0 {
                                state.set_current_lyric_offset_ms(0);
                            } else {
                                state.set_current_lyric_offset_ms(cur_offset + delta);
                            }
                        }
                    }
                });

            // Card 1: Font Size
            egui::Frame::new()
                .fill(theme.surface_container)
                .corner_radius(segmented_item_radius(1, 4, 22, 6))
                .inner_margin(Margin::same(14))
                .show(ui, |ui| {
                    let card_w = (sheet_inner_w - 28.0).max(120.0);
                    ui.set_width(card_w);
                    ui.set_max_width(card_w);
                    bold_label(ui, state.t("歌词字号", "Font Size"), 14.0, theme.on_surface);
                    ui.add_space(8.0);
                    if let Some(sz) = connected_button_group(
                        ui,
                        "lyr_font_sz",
                        &[
                            (LyricFontSize::Compact, state.t("紧凑", "Compact")),
                            (LyricFontSize::Standard, state.t("标准", "Standard")),
                            (LyricFontSize::Large, state.t("大号", "Large")),
                        ],
                        state.settings.lyrics_settings.font_size,
                        theme,
                    ) {
                        state.settings.lyrics_settings.font_size = sz;
                        state.mark_dirty();
                    }
                });

            // Card 2: Alignment
            egui::Frame::new()
                .fill(theme.surface_container)
                .corner_radius(segmented_item_radius(2, 4, 22, 6))
                .inner_margin(Margin::same(14))
                .show(ui, |ui| {
                    let card_w = (sheet_inner_w - 28.0).max(120.0);
                    ui.set_width(card_w);
                    ui.set_max_width(card_w);
                    bold_label(ui, state.t("对齐方式", "Alignment"), 14.0, theme.on_surface);
                    ui.add_space(8.0);
                    if let Some(align) = connected_button_group(
                        ui,
                        "lyr_align",
                        &[
                            (LyricAlignment::Left, state.t("左对齐", "Left")),
                            (LyricAlignment::Center, state.t("居中", "Center")),
                        ],
                        state.settings.lyrics_settings.alignment,
                        theme,
                    ) {
                        state.settings.lyrics_settings.alignment = align;
                        state.mark_dirty();
                    }
                });

            // Card 3: Switches
            egui::Frame::new()
                .fill(theme.surface_container)
                .corner_radius(segmented_item_radius(3, 4, 22, 6))
                .inner_margin(Margin::same(14))
                .show(ui, |ui| {
                    let card_w = (sheet_inner_w - 28.0).max(120.0);
                    ui.set_width(card_w);
                    ui.set_max_width(card_w);
                    if settings_switch_row(
                        ui,
                        card_w,
                        state.t("逐字卡拉 OK 高亮", "Word-by-Word Sweep"),
                        &mut state.settings.lyrics_settings.enable_word_karaoke,
                        theme,
                    ) {
                        state.mark_dirty();
                    }
                    ui.add_space(10.0);
                    let mut full = state.settings.lyrics_settings.bottom_control_style
                        == LyricBottomControlStyle::Full;
                    if settings_switch_row(
                        ui,
                        card_w,
                        state.t("歌词页底部播控", "Bottom Playback Controls"),
                        &mut full,
                        theme,
                    ) {
                        state.settings.lyrics_settings.bottom_control_style = if full {
                            LyricBottomControlStyle::Full
                        } else {
                            LyricBottomControlStyle::Compact
                        };
                        state.mark_dirty();
                    }
                });
        },
    );
    if dismissed {
        state.show_lyrics_settings_sheet = false;
    }
}

fn settings_switch_row(
    ui: &mut Ui,
    row_w: f32,
    label: &str,
    value: &mut bool,
    theme: &BusicTheme,
) -> bool {
    let mut changed = false;
    ui.allocate_ui_with_layout(vec2(row_w, 32.0), Layout::left_to_right(Align::Center), |ui| {
        let lbl_w = (row_w - 60.0).max(60.0);
        let clipped = truncate_to_width(ui.painter(), label, font_bold(14.0), lbl_w);
        let (lr, _) = ui.allocate_exact_size(vec2(lbl_w, 30.0), Sense::hover());
        paint_bold_text(
            ui.painter(),
            pos2(lr.left(), lr.center().y),
            Align2::LEFT_CENTER,
            &clipped,
            14.0,
            theme.on_surface,
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if toggle_switch(ui, value, theme).changed() {
                changed = true;
            }
        });
    });
    changed
}

pub fn show_lyrics_search_sheet(
    ctx: &egui::Context,
    state: &mut BusicState,
    theme: &BusicTheme,
) {
    let title = state.t("搜索匹配歌词", "Search & Match Lyrics").to_string();
    let hint = state.t("输入歌名或歌手…", "Song title or artist…").to_string();
    let search_lbl = state.t("搜索", "Search").to_string();
    let dismissed = modal_bottom_sheet(
        ctx,
        "lyrics_search_sheet",
        &title,
        0.78,
        theme,
        state.insets.bottom,
        |ui| {
            ui.horizontal(|ui| {
                let field_w = (ui.available_width() - 86.0).max(120.0);
                let submitted = ui
                    .allocate_ui(vec2(field_w, 44.0), |ui| {
                        m3e_text_field(
                            ui,
                            &mut state.lyrics_search_query,
                            &hint,
                            Some(Icon::Search),
                            theme,
                        )
                        .1
                    })
                    .inner;
                if submitted {
                    state.trigger_lyrics_search();
                }
                if filled_pill_button(ui, &search_lbl, None, theme.primary, theme.on_primary)
                    .clicked()
                {
                    state.trigger_lyrics_search();
                }
            });

            ui.add_space(12.0);

            if state.lyrics_search_loading {
                ui.label(
                    RichText::new(state.t("搜索中…", "Searching…"))
                        .color(theme.on_surface_variant),
                );
            } else {
                let results = state.lyrics_search_results.clone();
                let len = results.len();
                ScrollArea::vertical().max_height(330.0).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    for (idx, cand) in results.iter().enumerate() {
                        let (rect, resp) = ui.allocate_exact_size(
                            vec2(ui.available_width(), 60.0),
                            Sense::click(),
                        );
                        ui.painter().rect_filled(
                            rect,
                            segmented_item_radius(idx, len, 20, 6),
                            theme.surface_container,
                        );
                        let tw = (rect.width() - 28.0).max(60.0);
                        let t_str =
                            truncate_to_width(ui.painter(), &cand.title, font_medium(14.5), tw);
                        paint_medium_text(
                            ui.painter(),
                            pos2(rect.left() + 14.0, rect.center().y - 9.0),
                            Align2::LEFT_CENTER,
                            &t_str,
                            14.5,
                            theme.on_surface,
                        );
                        let badge = cand.source.online_badge().unwrap_or("WEB");
                        ui.painter().text(
                            pos2(rect.left() + 14.0, rect.center().y + 10.5),
                            Align2::LEFT_CENTER,
                            truncate_to_width(
                                ui.painter(),
                                &format!("[{badge}] {} · {}", cand.artist, cand.album),
                                font_regular(12.0),
                                tw,
                            ),
                            font_regular(12.0),
                            theme.on_surface_variant,
                        );
                        if resp.clicked() {
                            state.apply_lyric_candidate(cand);
                        }
                    }
                });
            }
        },
    );
    if dismissed {
        state.show_lyrics_search_sheet = false;
    }
}
