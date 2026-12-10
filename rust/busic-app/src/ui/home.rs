use busic_core::model::{ArtworkPalette, BusicBottomTab, palette_for_seed};
use egui::{
    Align, Align2, Color32, CornerRadius, Id, Layout, Margin, Pos2, Rect, RichText, ScrollArea,
    Sense, Stroke, Ui, UiBuilder, pos2, vec2,
};
use egui::scroll_area::{ScrollBarVisibility, ScrollSource};

use crate::platform::PermissionKind;
use crate::state::{
    BusicState, Route, SharedArtworkHero, SharedBadgeHero, SharedBadgeShape, SharedElementOrigin,
};
use crate::ui::components::{
    bold_label, card_frame, filled_pill_button, icon_button, paint_artwork_rect,
    paint_artwork_rect_parallax, paint_bold_text, paint_medium_text, render_segmented_tracks,
    section_header, truncate_to_width,
};
use crate::ui::icons::{Icon, paint_icon, paint_icon_rotated};
use crate::ui::motion::{SpringSpec, advance_phase, animate_spring, stagger_entrance};
use crate::ui::shapes::{
    paint_elevation_shadow, paint_home_ambient_aura, paint_mini_live_bars,
    paint_rounded_bottom_scrim, paint_scallop, paint_top_scrim, paint_wave_ribbon,
    segmented_item_radius,
};
use crate::ui::theme::{BusicTheme, font_bold, font_medium, font_regular};

pub fn show_root_screen(ui: &mut Ui, state: &mut BusicState, theme: &BusicTheme) {
    match state.bottom_tab {
        BusicBottomTab::Home => show_home_tab(ui, state, theme),
        BusicBottomTab::Mine => show_mine_tab(ui, state, theme),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HomeAxisLock {
    Undecided,
    Horizontal(Id),
    Vertical,
}

#[derive(Clone, Copy)]
struct HomeGestureState {
    lock: HomeAxisLock,
    press_origin: Option<Pos2>,
    press_scroll_y: f32,
    was_down: bool,
    moved_beyond_tap: bool,
    vel_x: f32,
}

impl Default for HomeGestureState {
    fn default() -> Self {
        Self {
            lock: HomeAxisLock::Undecided,
            press_origin: None,
            press_scroll_y: 0.0,
            was_down: false,
            moved_beyond_tap: false,
            vel_x: 0.0,
        }
    }
}

#[derive(Clone, Copy)]
struct CarouselScrollState {
    offset_x: f32,
    vel_x: f32,
    max_offset: f32,
    last_time: f64,
}

impl Default for CarouselScrollState {
    fn default() -> Self {
        Self {
            offset_x: 0.0,
            vel_x: 0.0,
            max_offset: 0.0,
            last_time: 0.0,
        }
    }
}

#[derive(Clone, Copy)]
struct CarouselTouchSnapshot {
    lock: HomeAxisLock,
    is_down: bool,
    press_origin: Option<Pos2>,
    moved_beyond_tap: bool,
    tap_release: Option<(Pos2, Pos2)>,
}

#[inline]
fn fade_c(c: Color32, alpha: f32) -> Color32 {
    if alpha >= 0.995 {
        c
    } else {
        c.gamma_multiply(alpha.clamp(0.0, 1.0))
    }
}

/// Ensures crisp MD3 badge contrast on top of a tonal container across all Android 14/15/16
/// Monet variants (including dark themes where `tertiary_container` may be a bright accent tone).
#[inline]
fn tonal_badge_pair(
    container: Color32,
    accent: Color32,
    on_accent: Color32,
    on_container: Color32,
) -> (Color32, Color32) {
    let luma = |c: Color32| {
        0.2126 * (c.r() as f32 / 255.0)
            + 0.7152 * (c.g() as f32 / 255.0)
            + 0.0722 * (c.b() as f32 / 255.0)
    };
    if (luma(container) - luma(accent)).abs() >= 0.22 {
        (accent, on_accent)
    } else {
        (on_container, container)
    }
}

fn show_home_tab(ui: &mut Ui, state: &mut BusicState, theme: &BusicTheme) {
    let ctx = ui.ctx().clone();
    let now_s = ctx.input(|i| i.time);
    if crate::ui::now_playing::is_now_playing_fully_opaque(&ctx) {
        return;
    }
    let time_s = now_s as f32;
    let is_playing = state.playback.is_playing;

    // App-open staggered entrance: ONLY plays when opening the App (cold launch or resuming from background)
    let home_epoch = state.home_entrance_epoch;
    let enter_scope = Id::unique("home_stagger");
    let e_header = stagger_entrance(&ctx, enter_scope, home_epoch, 0, 0.055);
    let e_bento_l = stagger_entrance(&ctx, enter_scope, home_epoch, 1, 0.055);
    let e_bento_rt = stagger_entrance(&ctx, enter_scope, home_epoch, 2, 0.055);
    let e_bento_rb = stagger_entrance(&ctx, enter_scope, home_epoch, 3, 0.055);
    let e_recent = stagger_entrance(&ctx, enter_scope, home_epoch, 4, 0.055);

    // Smoothly integrated continuous motion phases (zero snap on play/pause!)
    let aura_phase = advance_phase(
        &ctx,
        Id::unique("home_aura_phase"),
        if is_playing { 0.48 } else { 0.22 },
    );
    let scallop_phase = advance_phase(
        &ctx,
        Id::unique("home_scallop_phase"),
        if is_playing { 0.62 } else { 0.16 },
    );
    let wave_phase = advance_phase(
        &ctx,
        Id::unique("home_wave_phase"),
        if is_playing { 4.4 } else { 1.45 },
    );
    let wave_amp = animate_spring(
        &ctx,
        Id::unique("home_wave_amp"),
        if is_playing { 4.2 } else { 1.55 },
        SpringSpec::EFFECTS,
    );
    let cookie_phase = advance_phase(
        &ctx,
        Id::unique("home_cookie_phase"),
        if is_playing { 0.36 } else { 0.14 },
    );
    let scan_spin = advance_phase(
        &ctx,
        Id::unique("home_scan_spin"),
        if state.local_scanning { 4.6 } else { 0.0 },
    );

    // Soft kinetic OKLCH top ambient aura with vertical scroll parallax
    let scroll_y = ctx.data(|d| d.get_temp::<f32>(Id::unique("home_scroll_y")).unwrap_or(0.0));
    let prev_scroll_y = ctx.data(|d| {
        d.get_temp::<f32>(Id::unique("home_scroll_y_prev"))
            .unwrap_or(scroll_y)
    });
    let was_scrolling_v = (scroll_y - prev_scroll_y).abs() > 2.5;
    ctx.data_mut(|d| d.insert_temp(Id::unique("home_scroll_y_prev"), scroll_y));

    // Directional-locking gesture arbiter between outer vertical scroll and inner horizontal carousels
    let any_overlay_open = state.is_route_transitioning()
        || state.show_queue_sheet
        || state.show_sleep_timer_sheet
        || state.show_stem_mixer_sheet
        || state.show_lyrics_settings_sheet
        || state.show_lyrics_search_sheet
        || state.track_action_target.is_some()
        || state.add_to_playlist_target.is_some()
        || state.show_create_playlist_dialog
        || state.show_add_online_source_dialog
        || state.show_netease_login_dialog
        || state.show_qq_account_dialog
        || state.qq_playlist_picker_track.is_some();

    let prev_carousels: Vec<(Id, Rect)> = ctx.data(|d| {
        d.get_temp::<Vec<(Id, Rect)>>(Id::unique("home_carousel_rects"))
            .unwrap_or_default()
    });
    let mut gesture = ctx.data(|d| {
        d.get_temp::<HomeGestureState>(Id::unique("home_gesture_state"))
            .unwrap_or_default()
    });

    let (dt, is_down, just_pressed, just_released, ptr_pos, ptr_origin, ptr_delta) =
        ctx.input(|i| {
            (
                i.stable_dt.clamp(0.001, 0.05),
                i.pointer.primary_down(),
                i.pointer.primary_pressed(),
                i.pointer.primary_released(),
                i.pointer.interact_pos(),
                i.pointer.press_origin(),
                i.pointer.delta(),
            )
        });
    let dock_top_y = ctx.content_rect().bottom() - state.insets.bottom - 76.0;
    let home_layer = ui.layer_id();

    let find_carousel_at = |p: Pos2| -> Option<Id> {
        if any_overlay_open || p.y >= dock_top_y {
            return None;
        }
        if let Some(top_layer) = ctx.layer_id_at(p) {
            if top_layer != home_layer {
                return None;
            }
        }
        prev_carousels
            .iter()
            .find(|(_, r)| r.contains(p))
            .map(|(id, _)| *id)
    };

    let mut tap_release: Option<(Pos2, Pos2)> = None;

    if any_overlay_open {
        gesture = HomeGestureState::default();
    } else if just_pressed || (!gesture.was_down && is_down) {
        let orig = ptr_pos.or(ptr_origin);
        gesture = HomeGestureState {
            lock: HomeAxisLock::Undecided,
            press_origin: orig,
            press_scroll_y: scroll_y,
            was_down: true,
            moved_beyond_tap: was_scrolling_v,
            vel_x: 0.0,
        };
        if let Some(cid) = orig.and_then(find_carousel_at) {
            // Stop ongoing carousel fling immediately when user catches it with a finger
            ctx.data_mut(|d| {
                let sid = cid.with("kscroll");
                if let Some(mut cs) = d.get_temp::<CarouselScrollState>(sid) {
                    cs.vel_x = 0.0;
                    d.insert_temp(sid, cs);
                }
            });
        }
    } else if is_down {
        gesture.was_down = true;
        let orig = gesture.press_origin.or(ptr_origin);
        if gesture.press_origin.is_none() {
            gesture.press_origin = orig;
        }
        if let (Some(orig), Some(cur)) = (orig, ptr_pos) {
            let total = cur - orig;
            let adx = total.x.abs();
            let ady = total.y.abs();
            if adx.max(ady) >= 8.0 {
                gesture.moved_beyond_tap = true;
            }
            if gesture.lock == HomeAxisLock::Undecided {
                if let Some(cid) = find_carousel_at(orig) {
                    if adx.max(ady) >= 6.0 {
                        if adx > ady * 1.18 {
                            gesture.lock = HomeAxisLock::Horizontal(cid);
                        } else {
                            gesture.lock = HomeAxisLock::Vertical;
                        }
                    }
                } else {
                    gesture.lock = HomeAxisLock::Vertical;
                }
            }
            if let HomeAxisLock::Horizontal(cid) = gesture.lock {
                ctx.data_mut(|d| {
                    let sid = cid.with("kscroll");
                    let mut cs = d
                        .get_temp::<CarouselScrollState>(sid)
                        .unwrap_or(CarouselScrollState {
                            last_time: now_s,
                            ..Default::default()
                        });
                    let step = (-ptr_delta.x).clamp(-140.0, 140.0);
                    let resisted = if cs.offset_x < 0.0 || cs.offset_x > cs.max_offset {
                        step * 0.34
                    } else {
                        step
                    };
                    cs.offset_x += resisted;
                    cs.vel_x = 0.0;
                    cs.last_time = now_s;
                    d.insert_temp(sid, cs);
                });
                let inst_v = (-ptr_delta.x / dt).clamp(-2600.0, 2600.0);
                gesture.vel_x = if ptr_delta.x.abs() > 0.05 {
                    gesture.vel_x * 0.52 + inst_v * 0.48
                } else {
                    gesture.vel_x * 0.60
                };
            }
        }
    } else if just_released || gesture.was_down {
        if let HomeAxisLock::Horizontal(cid) = gesture.lock {
            let release_vel = if gesture.vel_x.abs() > 45.0 {
                gesture.vel_x
            } else {
                0.0
            };
            ctx.data_mut(|d| {
                let sid = cid.with("kscroll");
                let mut cs = d
                    .get_temp::<CarouselScrollState>(sid)
                    .unwrap_or(CarouselScrollState {
                        last_time: now_s,
                        ..Default::default()
                    });
                cs.vel_x = release_vel;
                cs.last_time = now_s;
                d.insert_temp(sid, cs);
            });
        } else if !gesture.moved_beyond_tap && gesture.lock == HomeAxisLock::Undecided {
            if let (Some(orig), Some(rel)) = (gesture.press_origin, ptr_pos.or(gesture.press_origin)) {
                if (rel - orig).length() < 12.0 && find_carousel_at(orig).is_some() {
                    tap_release = Some((orig, rel));
                }
            }
        }
        gesture.lock = HomeAxisLock::Undecided;
        gesture.press_origin = None;
        gesture.was_down = false;
        gesture.moved_beyond_tap = false;
        gesture.vel_x = 0.0;
    }

    ctx.data_mut(|d| {
        d.insert_temp(Id::unique("home_gesture_state"), gesture);
    });

    let touch_snap = CarouselTouchSnapshot {
        lock: gesture.lock,
        is_down,
        press_origin: gesture.press_origin,
        moved_beyond_tap: gesture.moved_beyond_tap,
        tap_release,
    };
    let mut new_carousel_rects: Vec<(Id, Rect)> = Vec::with_capacity(3);

    let full_rect = ui.max_rect();
    let aura_h = 330.0 + state.insets.top;
    let aura_rect = Rect::from_min_size(
        pos2(full_rect.left(), full_rect.top() - scroll_y * 0.35),
        vec2(full_rect.width(), aura_h),
    );
    let aura_fade = (1.0 - scroll_y / 280.0).clamp(0.0, 1.0);
    paint_home_ambient_aura(ui.painter(), aura_rect, theme, aura_phase, aura_fade);

    let bottom_pad = state.insets.bottom
        + if state.playback.current_track.is_some() {
            156.0
        } else {
            86.0
        };

    let mut vertical_scroll = ScrollArea::vertical()
        .id_salt("home_scroll_v")
        .scroll_bar_visibility(ScrollBarVisibility::AlwaysHidden)
        .auto_shrink([false, false])
        .scroll_source(if matches!(gesture.lock, HomeAxisLock::Horizontal(_)) {
            ScrollSource::MOUSE_WHEEL
        } else {
            ScrollSource::ALL
        });
    if matches!(gesture.lock, HomeAxisLock::Horizontal(_)) {
        // Freeze outer vertical scroll at exact press offset while swiping a carousel horizontally
        vertical_scroll = vertical_scroll.vertical_scroll_offset(gesture.press_scroll_y);
    }

    let scroll_out = vertical_scroll.show(ui, |ui| {
            ui.add_space(state.insets.top + 10.0);
            let local_tracks = state.filtered_local_tracks();
            let hidden_key = state.hidden_source_card_key().map(|s| s.to_string());

            egui::Frame::new()
                .inner_margin(Margin::symmetric(16, 0))
                .show(ui, |ui| {
                    // 1. Minimalist Kinetic Editorial Header (zero subtitle / tagline)
                    {
                        let a_hdr = e_header.clamp(0.0, 1.0);
                        let hdr_dy = (1.0 - e_header) * 22.0;
                        let hdr_w = ui.available_width();
                        let (hdr_rect, _) =
                            ui.allocate_exact_size(vec2(hdr_w, 48.0), Sense::hover());

                        if a_hdr > 0.02 {
                        let word_pos = pos2(hdr_rect.left(), hdr_rect.center().y + hdr_dy);
                        let word_galley = ui.painter().layout_no_wrap(
                            "Busic".to_string(),
                            font_bold(34.0),
                            fade_c(theme.on_surface, a_hdr),
                        );
                        let word_w = word_galley.size().x;
                        paint_bold_text(
                            ui.painter(),
                            word_pos,
                            Align2::LEFT_CENTER,
                            "Busic",
                            34.0,
                            fade_c(theme.on_surface, a_hdr),
                        );

                        // Expressive live audio pulse pill (only when a track is loaded, tap -> Now Playing)
                        let has_track = state.playback.current_track.is_some();
                        let pulse_vis = animate_spring(
                            &ctx,
                            Id::unique("home_hdr_pulse_vis"),
                            if has_track { 1.0 } else { 0.0 },
                            SpringSpec::DEFAULT_SPATIAL,
                        );
                        if pulse_vis > 0.05 {
                            let pill_w = 38.0 * pulse_vis.clamp(0.0, 1.1);
                            let pill_h = 26.0 * pulse_vis.clamp(0.0, 1.05);
                            let pill_center = pos2(
                                hdr_rect.left() + word_w + 12.0 + pill_w * 0.5,
                                hdr_rect.center().y + 2.0 + hdr_dy,
                            );
                            let pill_rect =
                                Rect::from_center_size(pill_center, vec2(pill_w, pill_h));
                            let pill_resp = ui.interact(
                                pill_rect,
                                Id::unique("home_hdr_pulse_btn"),
                                Sense::click(),
                            );
                            let pill_sc = animate_spring(
                                &ctx,
                                Id::unique("home_hdr_pulse_sc"),
                                if pill_resp.is_pointer_button_down_on() {
                                    0.88
                                } else {
                                    1.0
                                },
                                SpringSpec::FAST_SPATIAL,
                            );
                            let draw_pill = Rect::from_center_size(
                                pill_rect.center(),
                                pill_rect.size() * pill_sc,
                            );
                            let pill_bg = fade_c(
                                if is_playing {
                                    theme.primary_container
                                } else {
                                    theme.surface_container_high
                                },
                                a_hdr,
                            );
                            let pill_fg = fade_c(
                                if is_playing {
                                    theme.on_primary_container
                                } else {
                                    theme.on_surface_variant
                                },
                                a_hdr,
                            );
                            let pill_r = CornerRadius::same((draw_pill.height() * 0.5).round() as u8);
                            ui.painter().rect_filled(draw_pill, pill_r, pill_bg);
                            paint_mini_live_bars(
                                ui.painter(),
                                draw_pill.center(),
                                now_s,
                                is_playing,
                                pill_fg,
                            );
                            if pill_resp.clicked() && has_track {
                                state.show_now_playing = true;
                            }
                        }

                        // Right circular pure MD3 tonal Search & rotating-gear Settings buttons
                        let set_center =
                            pos2(hdr_rect.right() - 22.0, hdr_rect.center().y + hdr_dy);
                        let src_center =
                            pos2(set_center.x - 52.0, hdr_rect.center().y + hdr_dy);
                        let hdr_btn_bg = theme.surface_container_high;

                        let src_rect = Rect::from_center_size(src_center, vec2(44.0, 44.0));
                        let src_resp = ui.interact(
                            src_rect,
                            Id::unique("home_hdr_search"),
                            Sense::click(),
                        );
                        let src_sc = animate_spring(
                            &ctx,
                            Id::unique("home_hdr_search_sc"),
                            if src_resp.is_pointer_button_down_on() {
                                0.88
                            } else {
                                1.0
                            },
                            SpringSpec::FAST_SPATIAL,
                        );
                        ui.painter().circle_filled(
                            src_center,
                            22.0 * src_sc,
                            fade_c(hdr_btn_bg, a_hdr),
                        );
                        paint_icon(
                            ui.painter(),
                            src_center,
                            19.0 * src_sc,
                            Icon::Search,
                            fade_c(theme.on_surface_variant, a_hdr),
                        );
                        if src_resp.clicked() {
                            state.navigate(Route::Search);
                        }

                        let set_rect = Rect::from_center_size(set_center, vec2(44.0, 44.0));
                        let set_resp = ui.interact(
                            set_rect,
                            Id::unique("home_hdr_settings"),
                            Sense::click(),
                        );
                        let set_sc = animate_spring(
                            &ctx,
                            Id::unique("home_hdr_settings_sc"),
                            if set_resp.is_pointer_button_down_on() {
                                0.88
                            } else {
                                1.0
                            },
                            SpringSpec::FAST_SPATIAL,
                        );
                        let gear_rot = animate_spring(
                            &ctx,
                            Id::unique("home_hdr_gear_rot"),
                            state.settings_gear_angle
                                + if set_resp.is_pointer_button_down_on() || set_resp.hovered() {
                                    0.75
                                } else {
                                    0.0
                                },
                            SpringSpec::GENTLE_ENTRANCE,
                        );
                        ui.painter().circle_filled(
                            set_center,
                            22.0 * set_sc,
                            fade_c(hdr_btn_bg, a_hdr),
                        );
                        paint_icon_rotated(
                            ui.painter(),
                            set_center,
                            19.0 * set_sc,
                            Icon::Settings,
                            gear_rot,
                            fade_c(theme.on_surface_variant, a_hdr),
                        );
                        if set_resp.clicked() {
                            state.navigate(Route::Settings);
                        }
                        }
                    }

                    ui.add_space(16.0);

                    // 2. Asymmetric MD3E Sculptural Bento Matrix (Local Hero + Daily & Favorites Stack)
                    let local_count = local_tracks.len();
                    let fav_count = state.favorite_tracks().len();
                    let daily_count = state.netease_daily_tracks.len();
                    let cur_is_fav = state
                        .playback
                        .current_track
                        .as_ref()
                        .map(|t| state.is_track_favorited(t))
                        .unwrap_or(false);

                    let avail = ui.available_width();
                    let gap = 10.0;
                    let bento_h = 192.0;
                    let left_w = ((avail - gap) * 0.54).max(150.0);
                    let right_w = (avail - gap - left_w).max(122.0);
                    let stack_h = (bento_h - gap) * 0.5;

                    let (bento_rect, _) =
                        ui.allocate_exact_size(vec2(avail, bento_h), Sense::hover());

                    // 2A. Left Tall Primary Hero Card: 本地音乐
                    {
                        let a_l = e_bento_l.clamp(0.0, 1.0);
                        let slot = Rect::from_min_size(bento_rect.min, vec2(left_w, bento_h));
                        let enter_dy = (1.0 - e_bento_l) * 38.0;
                        let enter_sc = 0.88 + 0.12 * a_l;

                        let card_resp =
                            ui.interact(slot, Id::unique("home_bento_local"), Sense::click());
                        let action_center = pos2(slot.right() - 28.0, slot.top() + 28.0 + enter_dy);
                        let action_rect = Rect::from_center_size(action_center, vec2(38.0, 38.0));
                        let action_resp = ui.interact(
                            action_rect,
                            Id::unique("home_bento_local_act"),
                            Sense::click(),
                        );

                        let press_sc = animate_spring(
                            &ctx,
                            Id::unique("home_local_press_sc"),
                            if card_resp.is_pointer_button_down_on()
                                && !action_resp.is_pointer_button_down_on()
                            {
                                0.962
                            } else {
                                1.0
                            },
                            SpringSpec::FAST_SPATIAL,
                        );
                        let corner_r = animate_spring(
                            &ctx,
                            Id::unique("home_local_cr"),
                            if card_resp.is_pointer_button_down_on()
                                && !action_resp.is_pointer_button_down_on()
                            {
                                25.0
                            } else {
                                32.0
                            },
                            SpringSpec::FAST_SPATIAL,
                        )
                        .round()
                        .clamp(16.0, 40.0) as u8;

                        let draw_rect = Rect::from_center_size(
                            slot.center() + vec2(0.0, enter_dy),
                            slot.size() * (press_sc * enter_sc),
                        );
                        let (p_badge_bg, p_badge_fg) = tonal_badge_pair(
                            theme.primary_container,
                            theme.primary,
                            theme.on_primary,
                            theme.on_primary_container,
                        );
                        let emblem_c = pos2(draw_rect.left() + 42.0, draw_rect.top() + 42.0);
                        let is_hidden = hidden_key.as_deref() == Some("home_local");
                        let ns_l = a_l * state.non_shared_card_alpha("home_local", &ctx);

                        if a_l > 0.02 && !is_hidden {
                        ui.painter().rect_filled(
                            draw_rect,
                            CornerRadius::same(corner_r),
                            fade_c(theme.primary_container, a_l),
                        );

                        // Dual-harmonic flowing acoustic wave ribbon safely above bottom corner curve (non-shared -> smooth fade-in)
                        if ns_l > 0.02 {
                        let wave_rect = Rect::from_min_max(
                            pos2(draw_rect.left() + 20.0, draw_rect.bottom() - 25.0),
                            pos2(draw_rect.right() - 20.0, draw_rect.bottom() - 11.0),
                        );
                        paint_wave_ribbon(
                            ui.painter(),
                            wave_rect,
                            wave_phase * 0.72 + 1.4,
                            wave_amp * 0.72,
                            0.11,
                            1.5,
                            p_badge_bg.gamma_multiply(if is_playing { 0.18 } else { 0.11 } * ns_l),
                        );
                        paint_wave_ribbon(
                            ui.painter(),
                            wave_rect,
                            wave_phase,
                            wave_amp,
                            0.145,
                            2.3,
                            p_badge_bg.gamma_multiply(if is_playing { 0.38 } else { 0.22 } * ns_l),
                        );
                        }

                        // Clean rotating 8-lobe Scallop polygon emblem ONLY (no outer rings)
                        paint_scallop(
                            ui.painter(),
                            emblem_c,
                            24.5,
                            21.0,
                            8,
                            scallop_phase,
                            fade_c(p_badge_bg, a_l),
                        );
                        paint_icon(
                            ui.painter(),
                            emblem_c,
                            19.5,
                            Icon::MusicNote,
                            fade_c(p_badge_fg, a_l),
                        );

                        // Top-right tactile action button (non-shared -> fades in smoothly)
                        let act_sc = animate_spring(
                            &ctx,
                            Id::unique("home_local_act_sc"),
                            if action_resp.is_pointer_button_down_on() {
                                0.86
                            } else {
                                1.0
                            },
                            SpringSpec::FAST_SPATIAL,
                        );
                        let act_c = pos2(draw_rect.right() - 28.0, draw_rect.top() + 28.0);
                        if ns_l > 0.02 {
                        if local_count > 0 {
                            ui.painter()
                                .circle_filled(act_c, 18.0 * act_sc, fade_c(p_badge_bg, ns_l));
                            paint_icon(
                                ui.painter(),
                                act_c,
                                14.5 * act_sc,
                                Icon::Play,
                                fade_c(p_badge_fg, ns_l),
                            );
                        } else {
                            ui.painter().circle_filled(
                                act_c,
                                18.0 * act_sc,
                                p_badge_bg.gamma_multiply(0.14 * ns_l),
                            );
                            paint_icon_rotated(
                                ui.painter(),
                                act_c,
                                17.0 * act_sc,
                                Icon::Refresh,
                                scan_spin,
                                fade_c(theme.on_primary_container, ns_l),
                            );
                        }
                        }

                        // Expressive oversized animated track count (non-shared -> fades in) + shared title
                        let anim_cnt = animate_spring(
                            &ctx,
                            Id::unique("home_local_cnt_anim"),
                            local_count as f32,
                            SpringSpec::EFFECTS,
                        )
                        .round()
                        .max(0.0) as usize;
                        if ns_l > 0.02 {
                        let cnt_str = anim_cnt.to_string();
                        paint_bold_text(
                            ui.painter(),
                            pos2(draw_rect.left() + 20.0, draw_rect.bottom() - 70.0),
                            Align2::LEFT_CENTER,
                            &cnt_str,
                            38.0,
                            fade_c(theme.on_primary_container, ns_l),
                        );
                        }
                        paint_bold_text(
                            ui.painter(),
                            pos2(draw_rect.left() + 20.0, draw_rect.bottom() - 39.0),
                            Align2::LEFT_CENTER,
                            state.t("本地音乐", "Local"),
                            16.5,
                            theme.on_primary_container.gamma_multiply(0.86 * a_l),
                        );
                        }

                        if action_resp.clicked() {
                            if let Some(first) = local_tracks.first().cloned() {
                                state.play_track(first, local_tracks.clone());
                            } else if state.platform.has_permission(PermissionKind::Audio) {
                                state.trigger_local_scan();
                            } else {
                                state
                                    .platform
                                    .request_permission(PermissionKind::Audio);
                            }
                        } else if card_resp.clicked() {
                            state.navigate_from(
                                Route::LocalMusic,
                                SharedElementOrigin {
                                    card_key: "home_local".to_string(),
                                    card_rect: slot,
                                    launch_rect: draw_rect,
                                    corner_radius: 32.0,
                                    container_fill: theme.primary_container,
                                    artwork: None,
                                    badge: Some(SharedBadgeHero {
                                        center: pos2(slot.left() + 42.0, slot.top() + 42.0),
                                        radius: 24.5,
                                        shape: SharedBadgeShape::Scallop8,
                                        icon: Icon::MusicNote,
                                        bg: p_badge_bg,
                                        fg: p_badge_fg,
                                        title: state.t("本地音乐", "Local").to_string(),
                                        title_pos: pos2(slot.left() + 20.0, slot.bottom() - 39.0),
                                        title_size: 16.5,
                                        title_color: theme.on_primary_container.gamma_multiply(0.86),
                                    }),
                                },
                            );
                        }
                    }

                    // 2B. Right Stacked Expressive Pair: 每日推荐 + 我喜欢
                    {
                        let a_rt = e_bento_rt.clamp(0.0, 1.0);
                        let enter_dy_rt = (1.0 - e_bento_rt) * 34.0;
                        let enter_sc_rt = 0.88 + 0.12 * a_rt;
                        let a_rb = e_bento_rb.clamp(0.0, 1.0);
                        let enter_dy_rb = (1.0 - e_bento_rb) * 34.0;
                        let enter_sc_rb = 0.88 + 0.12 * a_rb;
                        let rx = bento_rect.left() + left_w + gap;

                        // Top Right: 每日推荐 (`tertiary_container`, morphing 4-lobe Cookie + twinkling sparkles)
                        let top_slot = Rect::from_min_size(pos2(rx, bento_rect.top()), vec2(right_w, stack_h));
                        let top_resp = ui.interact(
                            top_slot,
                            Id::unique("home_bento_daily"),
                            Sense::click(),
                        );
                        let top_sc = animate_spring(
                            &ctx,
                            Id::unique("home_daily_sc"),
                            if top_resp.is_pointer_button_down_on() {
                                0.955
                            } else {
                                1.0
                            },
                            SpringSpec::FAST_SPATIAL,
                        );
                        let top_cr = animate_spring(
                            &ctx,
                            Id::unique("home_daily_cr"),
                            if top_resp.is_pointer_button_down_on() {
                                20.0
                            } else {
                                28.0
                            },
                            SpringSpec::FAST_SPATIAL,
                        )
                        .round() as u8;
                        let top_draw = Rect::from_center_size(
                            top_slot.center() + vec2(0.0, enter_dy_rt),
                            top_slot.size() * (top_sc * enter_sc_rt),
                        );
                        let (t_badge_bg, t_badge_fg) = tonal_badge_pair(
                            theme.tertiary_container,
                            theme.tertiary,
                            theme.on_tertiary,
                            theme.on_tertiary_container,
                        );
                        let badge_c = pos2(top_draw.left() + 28.0, top_draw.top() + 28.0);
                        let top_hidden = hidden_key.as_deref() == Some("home_daily");
                        let ns_rt = a_rt * state.non_shared_card_alpha("home_daily", &ctx);

                        if a_rt > 0.02 && !top_hidden {
                        ui.painter().rect_filled(
                            top_draw,
                            CornerRadius::same(top_cr),
                            fade_c(theme.tertiary_container, a_rt),
                        );

                        // Clean 4-lobe rocking Cookie emblem ONLY (no outer halo ring)
                        let rock = 0.39 + 0.14 * (cookie_phase * 2.0).sin();
                        paint_scallop(
                            ui.painter(),
                            badge_c,
                            17.8,
                            15.0,
                            4,
                            rock,
                            fade_c(t_badge_bg, a_rt),
                        );
                        paint_icon_rotated(
                            ui.painter(),
                            badge_c,
                            15.8,
                            Icon::Sparkles,
                            (time_s * 1.1).sin() * 0.25,
                            fade_c(t_badge_fg, a_rt),
                        );
                        // Non-shared ornaments & count/chevron fade in smoothly upon card return
                        if ns_rt > 0.02 {
                        let tw1 = 0.55 + 0.45 * (time_s * 3.1).sin();
                        paint_icon(
                            ui.painter(),
                            pos2(badge_c.x + 21.0, badge_c.y - 10.0),
                            7.5 * tw1,
                            Icon::Sparkles,
                            t_badge_bg.gamma_multiply(0.46 * tw1 * ns_rt),
                        );
                        let tw2 = 0.45 + 0.55 * (time_s * 2.4 + 2.0).cos();
                        paint_icon(
                            ui.painter(),
                            pos2(top_draw.right() - 28.0, top_draw.bottom() - 22.0),
                            10.0 * tw2,
                            Icon::Sparkles,
                            t_badge_bg.gamma_multiply(0.20 * tw2 * ns_rt),
                        );

                        if daily_count > 0 {
                            paint_bold_text(
                                ui.painter(),
                                pos2(top_draw.right() - 15.0, top_draw.top() + 28.0),
                                Align2::RIGHT_CENTER,
                                &daily_count.to_string(),
                                18.0,
                                theme.on_tertiary_container.gamma_multiply(0.58 * ns_rt),
                            );
                        } else {
                            paint_icon(
                                ui.painter(),
                                pos2(top_draw.right() - 18.0, top_draw.top() + 28.0),
                                14.0,
                                Icon::ChevronRight,
                                theme.on_tertiary_container.gamma_multiply(0.50 * ns_rt),
                            );
                        }
                        }
                        paint_bold_text(
                            ui.painter(),
                            pos2(top_draw.left() + 16.0, top_draw.bottom() - 21.0),
                            Align2::LEFT_CENTER,
                            state.t("每日推荐", "Daily"),
                            15.5,
                            fade_c(theme.on_tertiary_container, a_rt),
                        );
                        }
                        if top_resp.clicked() {
                            state.navigate_from(
                                Route::NeteaseDaily,
                                SharedElementOrigin {
                                    card_key: "home_daily".to_string(),
                                    card_rect: top_slot,
                                    launch_rect: top_draw,
                                    corner_radius: 28.0,
                                    container_fill: theme.tertiary_container,
                                    artwork: None,
                                    badge: Some(SharedBadgeHero {
                                        center: pos2(top_slot.left() + 28.0, top_slot.top() + 28.0),
                                        radius: 17.8,
                                        shape: SharedBadgeShape::Cookie4,
                                        icon: Icon::Sparkles,
                                        bg: t_badge_bg,
                                        fg: t_badge_fg,
                                        title: state.t("每日推荐", "Daily").to_string(),
                                        title_pos: pos2(
                                            top_slot.left() + 16.0,
                                            top_slot.bottom() - 21.0,
                                        ),
                                        title_size: 15.5,
                                        title_color: theme.on_tertiary_container,
                                    }),
                                },
                            );
                        }

                        // Bottom Right: 我喜欢 (`secondary_container`, double-beat pulsing Squircle Heart)
                        let bot_slot = Rect::from_min_size(
                            pos2(rx, bento_rect.top() + stack_h + gap),
                            vec2(right_w, stack_h),
                        );
                        let bot_resp = ui.interact(
                            bot_slot,
                            Id::unique("home_bento_fav"),
                            Sense::click(),
                        );
                        let bot_sc = animate_spring(
                            &ctx,
                            Id::unique("home_fav_sc"),
                            if bot_resp.is_pointer_button_down_on() {
                                0.955
                            } else {
                                1.0
                            },
                            SpringSpec::FAST_SPATIAL,
                        );
                        let bot_cr = animate_spring(
                            &ctx,
                            Id::unique("home_fav_cr"),
                            if bot_resp.is_pointer_button_down_on() {
                                20.0
                            } else {
                                28.0
                            },
                            SpringSpec::FAST_SPATIAL,
                        )
                        .round() as u8;
                        let bot_draw = Rect::from_center_size(
                            bot_slot.center() + vec2(0.0, enter_dy_rb),
                            bot_slot.size() * (bot_sc * enter_sc_rb),
                        );
                        let (s_badge_bg, s_badge_fg) = tonal_badge_pair(
                            theme.secondary_container,
                            theme.secondary,
                            theme.on_secondary,
                            theme.on_secondary_container,
                        );
                        let heart_c = pos2(bot_draw.left() + 28.0, bot_draw.top() + 28.0);
                        let heart_bg = if cur_is_fav { theme.heart } else { s_badge_bg };
                        let heart_fg = if cur_is_fav { Color32::WHITE } else { s_badge_fg };
                        let bot_hidden = hidden_key.as_deref() == Some("home_fav");
                        let ns_rb = a_rb * state.non_shared_card_alpha("home_fav", &ctx);

                        if a_rb > 0.02 && !bot_hidden {
                        ui.painter().rect_filled(
                            bot_draw,
                            CornerRadius::same(bot_cr),
                            fade_c(theme.secondary_container, a_rb),
                        );

                        // Calm static Squircle Heart emblem (no heartbeat pulse or expanding ring)
                        ui.painter().rect_filled(
                            Rect::from_center_size(heart_c, vec2(34.0, 34.0)),
                            CornerRadius::same(12),
                            fade_c(heart_bg, a_rb),
                        );
                        paint_icon(
                            ui.painter(),
                            heart_c,
                            16.2,
                            Icon::HeartFilled,
                            fade_c(heart_fg, a_rb),
                        );

                        if ns_rb > 0.02 {
                        paint_bold_text(
                            ui.painter(),
                            pos2(bot_draw.right() - 15.0, bot_draw.top() + 28.0),
                            Align2::RIGHT_CENTER,
                            &fav_count.to_string(),
                            18.0,
                            theme.on_secondary_container.gamma_multiply(0.58 * ns_rb),
                        );
                        }
                        paint_bold_text(
                            ui.painter(),
                            pos2(bot_draw.left() + 16.0, bot_draw.bottom() - 21.0),
                            Align2::LEFT_CENTER,
                            state.t("我喜欢", "Favorites"),
                            15.5,
                            fade_c(theme.on_secondary_container, a_rb),
                        );
                        }
                        if bot_resp.clicked() {
                            state.navigate_from(
                                Route::Favorites,
                                SharedElementOrigin {
                                    card_key: "home_fav".to_string(),
                                    card_rect: bot_slot,
                                    launch_rect: bot_draw,
                                    corner_radius: 28.0,
                                    container_fill: theme.secondary_container,
                                    artwork: None,
                                    badge: Some(SharedBadgeHero {
                                        center: pos2(bot_slot.left() + 28.0, bot_slot.top() + 28.0),
                                        radius: 17.0,
                                        shape: SharedBadgeShape::Squircle,
                                        icon: Icon::HeartFilled,
                                        bg: heart_bg,
                                        fg: heart_fg,
                                        title: state.t("我喜欢", "Favorites").to_string(),
                                        title_pos: pos2(
                                            bot_slot.left() + 16.0,
                                            bot_slot.bottom() - 21.0,
                                        ),
                                        title_size: 15.5,
                                        title_color: theme.on_secondary_container,
                                    }),
                                },
                            );
                        }
                    }

                    ui.add_space(10.0);

                    // 3. Expressive Recent Plays Ribbon with Overlapping Circular Artwork Collage
                    {
                        let a_rec = e_recent.clamp(0.0, 1.0);
                        let recent_tracks = state.recent_tracks();
                        let recent_count = recent_tracks.len();
                        let enter_dy = (1.0 - e_recent) * 32.0;
                        let enter_sc = 0.91 + 0.09 * a_rec;

                        let (slot, resp) =
                            ui.allocate_exact_size(vec2(avail, 68.0), Sense::click());
                        let press_sc = animate_spring(
                            &ctx,
                            Id::unique("home_recent_sc"),
                            if resp.is_pointer_button_down_on() {
                                0.972
                            } else {
                                1.0
                            },
                            SpringSpec::FAST_SPATIAL,
                        );
                        let draw_rect = Rect::from_center_size(
                            slot.center() + vec2(0.0, enter_dy),
                            slot.size() * (press_sc * enter_sc),
                        );
                        let rec_bg = if theme.dark {
                            theme.surface_container_high
                        } else {
                            theme.surface_container
                        };
                        let clk_c = pos2(draw_rect.left() + 34.0, draw_rect.center().y);
                        let rec_hidden = hidden_key.as_deref() == Some("home_recent");
                        let ns_rec = a_rec * state.non_shared_card_alpha("home_recent", &ctx);

                        if a_rec > 0.02 && !rec_hidden {
                        ui.painter().rect_filled(
                            draw_rect,
                            CornerRadius::same(27),
                            fade_c(rec_bg, a_rec),
                        );

                        // Clock badge (shared)
                        ui.painter().circle_filled(
                            clk_c,
                            20.0,
                            fade_c(theme.secondary_container, a_rec),
                        );
                        paint_icon(
                            ui.painter(),
                            clk_c,
                            17.5,
                            Icon::Clock,
                            fade_c(theme.on_secondary_container, a_rec),
                        );

                        // Title (shared) + numeric pill & recent covers (non-shared -> smooth fade-in)
                        let title_str = state.t("最近播放", "Recent");
                        let title_x = clk_c.x + 30.0;
                        let title_g = ui.painter().layout_no_wrap(
                            title_str.to_string(),
                            font_bold(15.5),
                            fade_c(theme.on_surface, a_rec),
                        );
                        paint_bold_text(
                            ui.painter(),
                            pos2(title_x, draw_rect.center().y),
                            Align2::LEFT_CENTER,
                            title_str,
                            15.5,
                            fade_c(theme.on_surface, a_rec),
                        );

                        if ns_rec > 0.02 {
                        let cnt_s = recent_count.to_string();
                        let cnt_g = ui.painter().layout_no_wrap(
                            cnt_s.clone(),
                            font_bold(11.5),
                            fade_c(theme.on_primary_container, ns_rec),
                        );
                        let badge_w = (cnt_g.size().x + 14.0).max(24.0);
                        let badge_r = Rect::from_center_size(
                            pos2(title_x + title_g.size().x + 10.0 + badge_w * 0.5, draw_rect.center().y),
                            vec2(badge_w, 22.0),
                        );
                        ui.painter().rect_filled(
                            badge_r,
                            CornerRadius::same(11),
                            fade_c(theme.primary_container, ns_rec),
                        );
                        paint_bold_text(
                            ui.painter(),
                            badge_r.center(),
                            Align2::CENTER_CENTER,
                            &cnt_s,
                            11.5,
                            fade_c(theme.on_primary_container, ns_rec),
                        );

                        // Right side: overlapping circular mini-artwork stack (up to 4 recent tracks)
                        let chev_x = draw_rect.right() - 20.0;
                        paint_icon(
                            ui.painter(),
                            pos2(chev_x, draw_rect.center().y),
                            15.0,
                            Icon::ChevronRight,
                            fade_c(theme.on_surface_variant, ns_rec),
                        );

                        let preview_count = recent_tracks.len().min(4);
                        if preview_count > 0 {
                            let art_d = 35.0;
                            let step = 23.0;
                            let right_most = chev_x - 29.0;
                            for idx in (0..preview_count).rev() {
                                let trk = &recent_tracks[idx];
                                let cx = right_most - (preview_count - 1 - idx) as f32 * step;
                                let bob = ((time_s * 1.6 + idx as f32 * 0.9).sin() * 1.2)
                                    * if is_playing { 1.0 } else { 0.35 };
                                let c = pos2(cx, draw_rect.center().y + bob);
                                ui.painter().circle_filled(
                                    c,
                                    art_d * 0.5 + 2.4,
                                    fade_c(rec_bg, ns_rec),
                                );
                                let art_r = Rect::from_center_size(c, vec2(art_d, art_d));
                                paint_artwork_rect_parallax(
                                    ui,
                                    art_r,
                                    art_d * 0.5,
                                    0.0,
                                    ns_rec,
                                    trk.album_art_uri.as_deref(),
                                    Some(trk.uri.as_str()),
                                    trk.file_path.as_deref(),
                                    trk.palette(),
                                    &mut state.artwork,
                                );
                            }
                        }
                        }
                        }

                        if resp.clicked() {
                            let rest_clk = pos2(slot.left() + 34.0, slot.center().y);
                            state.navigate_from(
                                Route::Recent,
                                SharedElementOrigin {
                                    card_key: "home_recent".to_string(),
                                    card_rect: slot,
                                    launch_rect: draw_rect,
                                    corner_radius: 27.0,
                                    container_fill: rec_bg,
                                    artwork: None,
                                    badge: Some(SharedBadgeHero {
                                        center: rest_clk,
                                        radius: 20.0,
                                        shape: SharedBadgeShape::Circle,
                                        icon: Icon::Clock,
                                        bg: theme.secondary_container,
                                        fg: theme.on_secondary_container,
                                        title: state.t("最近播放", "Recent").to_string(),
                                        title_pos: pos2(rest_clk.x + 30.0, slot.center().y),
                                        title_size: 15.5,
                                        title_color: theme.on_surface,
                                    }),
                                },
                            );
                        }
                    }
                });

            // 4. Primary MD3E Multi-Browse Hero Carousel (Edge-to-Edge): 推荐歌单
            if !state.netease_recommend_playlists.is_empty() {
                ui.add_space(22.0);
                let hdr_a = stagger_entrance(&ctx, enter_scope, home_epoch, 5, 0.052).clamp(0.0, 1.0);
                egui::Frame::new()
                    .inner_margin(Margin::symmetric(16, 0))
                    .show(ui, |ui| {
                        ui.multiply_opacity(hdr_a);
                        if section_header(
                            ui,
                            state.t("推荐歌单", "Recommended"),
                            Some(state.t("全部", "All")),
                            theme,
                        ) {
                            state.navigate(Route::NeteaseHub);
                        }
                    });
                ui.add_space(10.0);
                let playlists = state.netease_recommend_playlists.clone();
                let items: Vec<CarouselCardData> = playlists
                    .iter()
                    .map(|pl| CarouselCardData {
                        card_key: format!("home_rec_pl_{}", pl.id),
                        title: pl.name.clone(),
                        subtitle: pl.creator_name.clone(),
                        badge: (pl.track_count > 0).then(|| {
                            if state.is_zh() {
                                format!("{} 首", pl.track_count)
                            } else {
                                format!("{}", pl.track_count)
                            }
                        }),
                        cover_url: pl.cover_url.clone(),
                        track_uri: None,
                        file_path: None,
                        palette: palette_for_seed(&pl.name),
                    })
                    .collect();
                let reveal_card = state
                    .card_reveal
                    .as_ref()
                    .map(|r| (r.card_key.clone(), state.non_shared_card_alpha(&r.card_key, &ctx)));
                if let Some((clicked_idx, rest_rect, launch_rect, corner_r)) = md3e_hero_carousel(
                    ui,
                    "home_rec_carousel",
                    &items,
                    enter_scope,
                    home_epoch,
                    5,
                    touch_snap,
                    hidden_key.as_deref(),
                    reveal_card.as_ref().map(|(k, a)| (k.as_str(), *a)),
                    &mut new_carousel_rects,
                    theme,
                    &mut state.artwork,
                ) {
                    let pl = &playlists[clicked_idx];
                    let item = &items[clicked_idx];
                    state.load_netease_playlist_tracks(pl);
                    state.navigate_from(
                        Route::NeteasePlaylistDetail(pl.clone()),
                        SharedElementOrigin {
                            card_key: item.card_key.clone(),
                            card_rect: rest_rect,
                            launch_rect,
                            corner_radius: corner_r,
                            container_fill: theme.surface_container_low,
                            artwork: Some(SharedArtworkHero {
                                rect: rest_rect,
                                launch_rect,
                                radius: corner_r,
                                cover_url: pl.cover_url.clone(),
                                track_uri: None,
                                file_path: None,
                                palette: item.palette,
                            }),
                            badge: None,
                        },
                    );
                }
            }

            // 5. Local Albums MD3E Multi-Browse Hero Carousel (Edge-to-Edge)
            let local_albums = state.local_albums();
            if !local_albums.is_empty() {
                ui.add_space(22.0);
                let hdr_a = stagger_entrance(&ctx, enter_scope, home_epoch, 5, 0.052).clamp(0.0, 1.0);
                egui::Frame::new()
                    .inner_margin(Margin::symmetric(16, 0))
                    .show(ui, |ui| {
                        ui.multiply_opacity(hdr_a);
                        if section_header(
                            ui,
                            state.t("本地专辑", "Albums"),
                            Some(state.t("全部", "All")),
                            theme,
                        ) {
                            state.navigate(Route::LocalMusic);
                        }
                    });
                ui.add_space(10.0);
                let shown_albums: Vec<_> = local_albums.into_iter().take(12).collect();
                let items: Vec<CarouselCardData> = shown_albums
                    .iter()
                    .map(|alb| {
                        let first = alb.tracks.first();
                        CarouselCardData {
                            card_key: format!("home_loc_alb_{}", alb.id),
                            title: alb.title.clone(),
                            subtitle: alb.artist.clone(),
                            badge: Some(if state.is_zh() {
                                format!("{} 首", alb.tracks.len())
                            } else {
                                format!("{}", alb.tracks.len())
                            }),
                            cover_url: alb.album_art_uri.clone(),
                            track_uri: first.map(|t| t.uri.clone()),
                            file_path: first.and_then(|t| t.file_path.clone()),
                            palette: alb.palette,
                        }
                    })
                    .collect();
                let reveal_card = state
                    .card_reveal
                    .as_ref()
                    .map(|r| (r.card_key.clone(), state.non_shared_card_alpha(&r.card_key, &ctx)));
                if let Some((clicked_idx, rest_rect, launch_rect, corner_r)) = md3e_hero_carousel(
                    ui,
                    "home_local_alb_carousel",
                    &items,
                    enter_scope,
                    home_epoch,
                    5,
                    touch_snap,
                    hidden_key.as_deref(),
                    reveal_card.as_ref().map(|(k, a)| (k.as_str(), *a)),
                    &mut new_carousel_rects,
                    theme,
                    &mut state.artwork,
                ) {
                    let alb = shown_albums[clicked_idx].clone();
                    let item = &items[clicked_idx];
                    state.navigate_from(
                        Route::AlbumDetail {
                            title: alb.title,
                            artist: alb.artist,
                            tracks: alb.tracks,
                            cover_uri: alb.album_art_uri,
                        },
                        SharedElementOrigin {
                            card_key: item.card_key.clone(),
                            card_rect: rest_rect,
                            launch_rect,
                            corner_radius: corner_r,
                            container_fill: theme.primary_container,
                            artwork: Some(SharedArtworkHero {
                                rect: rest_rect,
                                launch_rect,
                                radius: corner_r,
                                cover_url: item.cover_url.clone(),
                                track_uri: item.track_uri.clone(),
                                file_path: item.file_path.clone(),
                                palette: item.palette,
                            }),
                            badge: None,
                        },
                    );
                }
            }

            // 6. Quick Picks ("随心听") — shown ONLY when tracks exist (zero empty prompt!)
            let quick_tracks: Vec<_> = {
                if !local_tracks.is_empty() {
                    local_tracks.into_iter().take(6).collect()
                } else if !state.netease_daily_tracks.is_empty() {
                    state.netease_daily_tracks.iter().take(6).cloned().collect()
                } else {
                    state.all_library_tracks().into_iter().take(6).collect()
                }
            };
            if !quick_tracks.is_empty() {
                ui.add_space(22.0);
                let qp_a = stagger_entrance(&ctx, enter_scope, home_epoch, 6, 0.052).clamp(0.0, 1.0);
                egui::Frame::new()
                    .inner_margin(Margin::symmetric(16, 0))
                    .show(ui, |ui| {
                        ui.multiply_opacity(qp_a);
                        if section_header(
                            ui,
                            state.t("随心听", "Quick Picks"),
                            Some(state.t("播放全部", "Play All")),
                            theme,
                        ) {
                            if let Some(first) = quick_tracks.first().cloned() {
                                state.play_track(first, quick_tracks.clone());
                            }
                        }
                        ui.add_space(8.0);
                        render_segmented_tracks(ui, &quick_tracks, state, theme);
                    });
            }

            // 7. Featured Albums MD3E Multi-Browse Hero Carousel (Edge-to-Edge)
            if !state.netease_home_albums.is_empty() {
                ui.add_space(22.0);
                let hdr_b = stagger_entrance(&ctx, enter_scope, home_epoch, 7, 0.052).clamp(0.0, 1.0);
                egui::Frame::new()
                    .inner_margin(Margin::symmetric(16, 0))
                    .show(ui, |ui| {
                        ui.multiply_opacity(hdr_b);
                        section_header(ui, state.t("精选专辑", "Featured Albums"), None, theme);
                    });
                ui.add_space(10.0);
                let albums = state.netease_home_albums.clone();
                let items: Vec<CarouselCardData> = albums
                    .iter()
                    .map(|alb| CarouselCardData {
                        card_key: format!("home_feat_alb_{}", alb.id),
                        title: alb.name.clone(),
                        subtitle: alb.artist.clone(),
                        badge: None,
                        cover_url: alb.cover_url.clone(),
                        track_uri: None,
                        file_path: None,
                        palette: palette_for_seed(&alb.name),
                    })
                    .collect();
                let reveal_card = state
                    .card_reveal
                    .as_ref()
                    .map(|r| (r.card_key.clone(), state.non_shared_card_alpha(&r.card_key, &ctx)));
                if let Some((clicked_idx, rest_rect, launch_rect, corner_r)) = md3e_hero_carousel(
                    ui,
                    "home_feat_alb_carousel",
                    &items,
                    enter_scope,
                    home_epoch,
                    7,
                    touch_snap,
                    hidden_key.as_deref(),
                    reveal_card.as_ref().map(|(k, a)| (k.as_str(), *a)),
                    &mut new_carousel_rects,
                    theme,
                    &mut state.artwork,
                ) {
                    let alb = &albums[clicked_idx];
                    let item = &items[clicked_idx];
                    state.load_netease_album_tracks(alb);
                    state.navigate_from(
                        Route::NeteaseAlbumDetail(alb.clone()),
                        SharedElementOrigin {
                            card_key: item.card_key.clone(),
                            card_rect: rest_rect,
                            launch_rect,
                            corner_radius: corner_r,
                            container_fill: theme.surface_container_low,
                            artwork: Some(SharedArtworkHero {
                                rect: rest_rect,
                                launch_rect,
                                radius: corner_r,
                                cover_url: alb.cover_url.clone(),
                                track_uri: None,
                                file_path: None,
                                palette: item.palette,
                            }),
                            badge: None,
                        },
                    );
                }
            }

            ui.add_space(bottom_pad);
        });

    let new_scroll_y = scroll_out.state.clamped_offset().y;
    ctx.data_mut(|d| {
        d.insert_temp(Id::unique("home_scroll_y"), new_scroll_y);
        d.insert_temp(Id::unique("home_carousel_rects"), new_carousel_rects);
    });

    // Smooth status-bar top fade scrim that rises gracefully as content scrolls beneath system icons
    let top_scrim_op = animate_spring(
        &ctx,
        Id::unique("home_top_scrim_op"),
        ((new_scroll_y - 6.0) / 28.0).clamp(0.0, 1.0),
        SpringSpec::EFFECTS,
    );
    if top_scrim_op > 0.01 && state.insets.top > 1.0 {
        let top_scrim_rect = Rect::from_min_size(
            full_rect.min,
            vec2(full_rect.width(), state.insets.top + 22.0),
        );
        paint_top_scrim(ui.painter(), top_scrim_rect, theme.surface, top_scrim_op);
    }
}

struct CarouselCardData {
    card_key: String,
    title: String,
    subtitle: String,
    badge: Option<String>,
    cover_url: Option<String>,
    track_uri: Option<String>,
    file_path: Option<String>,
    palette: ArtworkPalette,
}

/// Material 3 Expressive Multi-Browse Hero Carousel with custom axis-locked kinetic scrolling:
/// - Never hijacks vertical page drags (swiping up/down scrolls Home vertically natively).
/// - Locks outer vertical scroll while swiping horizontally (zero diagonal wobble).
/// - Zero press-scale/UV flicker while dragging, viewport culling + off-screen pre-warming,
///   smooth continuous focal scaling, corner morphing (`24dp <-> 32dp`), and cover parallax.
#[allow(clippy::too_many_arguments)]
fn md3e_hero_carousel(
    ui: &mut Ui,
    id_salt: &str,
    items: &[CarouselCardData],
    enter_scope: Id,
    enter_epoch: u64,
    enter_base_idx: usize,
    touch: CarouselTouchSnapshot,
    hidden_card_key: Option<&str>,
    reveal_card: Option<(&str, f32)>,
    registry: &mut Vec<(Id, Rect)>,
    theme: &BusicTheme,
    artwork: &mut crate::artwork::ArtworkCache,
) -> Option<(usize, Rect, Rect, f32)> {
    let mut clicked = None;
    let ctx = ui.ctx().clone();
    let carousel_id = Id::unique(("md3e_carousel", id_salt));
    let avail_w = ui.available_width().max(120.0);
    let viewport_h = 222.0;

    // Allocate viewport with Sense::hover() ONLY so outer vertical ScrollArea never loses drag!
    let (viewport, _) = ui.allocate_exact_size(vec2(avail_w, viewport_h), Sense::hover());
    registry.push((carousel_id, viewport));

    let lead_pad = 16.0;
    let card_slot_w = 196.0;
    let card_gap = 12.0;
    let stride = card_slot_w + card_gap;
    let content_w = if items.is_empty() {
        0.0
    } else {
        lead_pad * 2.0 + items.len() as f32 * card_slot_w + (items.len() - 1) as f32 * card_gap
    };
    let max_offset = (content_w - viewport.width()).max(0.0);

    // Step kinetic scroll physics & desktop horizontal mouse-wheel when not actively dragged
    let now_s = ctx.input(|i| i.time);
    let is_actively_dragged = touch.lock == HomeAxisLock::Horizontal(carousel_id);
    let wheel_dx = ctx.input(|i| {
        if let Some(hp) = i.pointer.hover_pos() {
            if viewport.contains(hp) {
                return i.smooth_scroll_delta.x;
            }
        }
        0.0
    });

    let (scroll_x, needs_repaint) = ctx.data_mut(|d| {
        let sid = carousel_id.with("kscroll");
        let mut cs = d
            .get_temp::<CarouselScrollState>(sid)
            .unwrap_or(CarouselScrollState {
                last_time: now_s,
                ..Default::default()
            });
        if !cs.offset_x.is_finite() {
            cs.offset_x = 0.0;
        }
        if !cs.vel_x.is_finite() {
            cs.vel_x = 0.0;
        }
        cs.max_offset = max_offset;
        let dt = ((now_s - cs.last_time) as f32).clamp(0.0, 0.05);
        cs.last_time = now_s;
        let mut repaint = false;

        if wheel_dx.abs() > 0.01 && !is_actively_dragged {
            cs.offset_x = (cs.offset_x - wheel_dx).clamp(0.0, max_offset);
            cs.vel_x = 0.0;
        }

        if !is_actively_dragged && dt > 0.0 {
            if cs.vel_x.abs() > 8.0 {
                cs.offset_x += cs.vel_x * dt;
                cs.vel_x *= (-5.4 * dt).exp();
                // Extra damping while overscrolled past either end
                if cs.offset_x < 0.0 || cs.offset_x > max_offset {
                    cs.vel_x *= (-12.0 * dt).exp();
                }
                repaint = true;
            } else {
                cs.vel_x = 0.0;
            }

            // Smooth elastic springback from rubber-band overscroll
            let clamped = cs.offset_x.clamp(0.0, max_offset);
            if (cs.offset_x - clamped).abs() > 0.25 {
                let pull = 1.0 - (-15.0 * dt).exp();
                cs.offset_x += (clamped - cs.offset_x) * pull;
                repaint = true;
            } else {
                cs.offset_x = clamped;
            }
        }

        d.insert_temp(sid, cs);
        (cs.offset_x, repaint)
    });
    if needs_repaint {
        ctx.request_repaint();
    }

    let focal_x = viewport.left() + (viewport.width() * 0.30).clamp(108.0, 146.0);
    let falloff = (viewport.width() * 0.65).max(185.0);
    let clip = viewport.intersect(ui.clip_rect());

    let mut clip_ui = ui.new_child(UiBuilder::new().max_rect(viewport));
    clip_ui.set_clip_rect(clip);
    {
        let ui = &mut clip_ui;

        for (idx, item) in items.iter().enumerate() {
            let slot_left = viewport.left() + lead_pad + idx as f32 * stride - scroll_x;
            let slot_right = slot_left + card_slot_w;

            // Aggressive off-screen culling + 1-card lookahead texture pre-warming
            if slot_right < viewport.left() - 230.0 || slot_left > viewport.right() + 230.0 {
                continue;
            }
            if slot_right < viewport.left() - 24.0 || slot_left > viewport.right() + 24.0 {
                let _ = artwork.get_or_load(
                    item.cover_url.as_deref(),
                    item.track_uri.as_deref(),
                    item.file_path.as_deref(),
                    &ctx,
                );
                continue;
            }

            // Per-card domino cascade during app-open launch (instant 1.0 once settled)
            let card_enter = stagger_entrance(
                &ctx,
                enter_scope,
                enter_epoch,
                enter_base_idx + idx.min(3),
                0.052,
            );
            let a_card = card_enter.clamp(0.0, 1.0);
            if a_card <= 0.02 || hidden_card_key == Some(item.card_key.as_str()) {
                continue;
            }
            let enter_dy = (1.0 - card_enter) * 38.0;
            let enter_sc = 0.88 + 0.12 * a_card;

            let slot_cx = slot_left + card_slot_w * 0.5;
            let dist = (slot_cx - focal_x) / falloff;
            let raw_focus = (1.0 - dist.abs().clamp(0.0, 1.0)).clamp(0.0, 1.0);
            let focus = raw_focus * raw_focus * (3.0 - 2.0 * raw_focus);

            let base_w = egui::lerp(178.0..=198.0, focus) * enter_sc;
            let base_h = egui::lerp(188.0..=212.0, focus) * enter_sc;
            let cy = viewport.center().y + (1.0 - focus) * 5.0 + enter_dy;
            let hit_rect = Rect::from_center_size(pos2(slot_cx, cy), vec2(base_w, base_h));

            // Only show tactile press compression while stationary tap-holding (zero flicker during drag!)
            let stationary_hold = touch.is_down
                && touch.lock == HomeAxisLock::Undecided
                && !touch.moved_beyond_tap
                && touch.press_origin.is_some_and(|p| hit_rect.contains(p));
            let press_sc = animate_spring(
                &ctx,
                carousel_id.with(("c_sc", idx)),
                if stationary_hold { 0.962 } else { 1.0 },
                SpringSpec::DEFAULT_SPATIAL,
            );

            let card_w = base_w * press_sc;
            let card_h = base_h * press_sc;
            let corner_r = egui::lerp(24.0..=32.0, focus).round();
            let card_rect = Rect::from_center_size(pos2(slot_cx, cy), vec2(card_w, card_h));

            // Non-shared overlay fade multiplier (fades smoothly 0 -> 1 right after shared cover lands)
            let rev_a = match reveal_card {
                Some((k, a)) if k == item.card_key.as_str() => a,
                _ => 1.0,
            };
            let ns_a = a_card * rev_a;

            // Continuous elevation shadow (non-shared -> fades in smoothly)
            let elev = focus * focus * 0.72 * ns_a;
            if elev > 0.03 {
                paint_elevation_shadow(
                    ui.painter(),
                    card_rect,
                    corner_r,
                    elev,
                    Color32::BLACK,
                    theme.dark,
                );
            }

            // Cover art (shared element -> full `a_card` opacity for zero-seam handoff)
            paint_artwork_rect_parallax(
                ui,
                card_rect,
                corner_r,
                dist.clamp(-1.0, 1.0),
                a_card,
                item.cover_url.as_deref(),
                item.track_uri.as_deref(),
                item.file_path.as_deref(),
                item.palette,
                artwork,
            );

            // Non-shared overlays (bottom dark scrim, top-left count pill, Play button, title/subtitle) fade in smoothly
            if ns_a > 0.02 {
            // Pixel-perfect rounded-bottom dark readability gradient matching exact corner_r
            paint_rounded_bottom_scrim(
                ui.painter(),
                card_rect,
                corner_r,
                card_h * 0.50,
                (206.0 * ns_a).round() as u8,
            );

            // Top-left frosted count pill (never clipped on right-peeking cards & diagonally balanced with Play)
            if let Some(badge) = &item.badge {
                let g = ui.painter().layout_no_wrap(
                    badge.clone(),
                    font_medium(10.5),
                    fade_c(Color32::WHITE, ns_a),
                );
                let bw = g.size().x + 16.0;
                let br = Rect::from_min_size(
                    pos2(card_rect.left() + 12.0, card_rect.top() + 12.0),
                    vec2(bw, 22.0),
                );
                ui.painter().rect_filled(
                    br,
                    CornerRadius::same(11),
                    Color32::from_rgba_unmultiplied(12, 15, 24, (142.0 * ns_a).round() as u8),
                );
                ui.painter().rect_stroke(
                    br,
                    CornerRadius::same(11),
                    Stroke::new(
                        0.7,
                        Color32::from_rgba_unmultiplied(255, 255, 255, (48.0 * ns_a).round() as u8),
                    ),
                    egui::StrokeKind::Inside,
                );
                paint_medium_text(
                    ui.painter(),
                    br.center(),
                    Align2::CENTER_CENTER,
                    badge,
                    10.5,
                    fade_c(Color32::WHITE, ns_a),
                );
            }

            // Clean zero-smudge blooming circular Play accent badge on focused hero card
            let raw_play = ((focus - 0.36) / 0.64).clamp(0.0, 1.0);
            let play_t = raw_play * raw_play * (3.0 - 2.0 * raw_play);
            let play_bloom = play_t * ns_a;
            if play_bloom > 0.04 {
                let pr = 17.0 * (0.62 + 0.38 * play_t);
                let pc = pos2(card_rect.right() - 25.0, card_rect.bottom() - 26.0);
                ui.painter().circle_filled(
                    pc,
                    pr,
                    theme.primary_container.gamma_multiply(0.96 * play_bloom),
                );
                paint_icon(
                    ui.painter(),
                    pc,
                    14.0 * (0.62 + 0.38 * play_t),
                    Icon::Play,
                    theme.on_primary_container.gamma_multiply(play_bloom),
                );
            }
            let reserve_right = egui::lerp(14.0..=44.0, play_t);

            // Crisp bold title & optional creator/artist overlaid inside bottom scrim
            let tx = card_rect.left() + 14.0;
            let tw = (card_rect.width() - 18.0 - reserve_right).max(56.0);
            let has_sub = !item.subtitle.trim().is_empty();
            let title_y = if has_sub {
                card_rect.bottom() - 36.5
            } else {
                card_rect.bottom() - 24.5
            };
            let t_str = truncate_to_width(ui.painter(), &item.title, font_bold(14.5), tw);
            paint_bold_text(
                ui.painter(),
                pos2(tx, title_y),
                Align2::LEFT_CENTER,
                &t_str,
                14.5,
                fade_c(Color32::WHITE, ns_a),
            );
            if has_sub {
                let s_str = truncate_to_width(
                    ui.painter(),
                    &item.subtitle,
                    font_regular(11.4),
                    tw,
                );
                ui.painter().text(
                    pos2(tx, card_rect.bottom() - 18.0),
                    Align2::LEFT_CENTER,
                    s_str,
                    font_regular(11.4),
                    Color32::from_rgba_unmultiplied(255, 255, 255, (204.0 * ns_a).round() as u8),
                );
            }
            }

            if let Some((orig, rel)) = touch.tap_release {
                if hit_rect.contains(orig) && hit_rect.contains(rel) {
                    clicked = Some((idx, hit_rect, card_rect, corner_r));
                }
            }
        }
    }

    clicked
}

fn show_mine_tab(ui: &mut Ui, state: &mut BusicState, theme: &BusicTheme) {
    let ctx = ui.ctx().clone();
    let bottom_pad = state.insets.bottom
        + if state.playback.current_track.is_some() {
            156.0
        } else {
            86.0
        };
    let hidden_key = state.hidden_source_card_key().map(|s| s.to_string());
    ScrollArea::vertical()
        .id_salt("mine_scroll_v")
        .scroll_bar_visibility(ScrollBarVisibility::AlwaysHidden)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(state.insets.top + 8.0);
            egui::Frame::new()
                .inner_margin(Margin::symmetric(16, 0))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        bold_label(ui, state.t("我的", "Mine"), 32.0, theme.on_surface);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let (set_slot, set_resp) =
                                ui.allocate_exact_size(vec2(42.0, 42.0), Sense::click());
                            let set_sc = animate_spring(
                                &ctx,
                                Id::unique("mine_hdr_settings_sc"),
                                if set_resp.is_pointer_button_down_on() {
                                    0.88
                                } else {
                                    1.0
                                },
                                SpringSpec::FAST_SPATIAL,
                            );
                            let gear_rot = animate_spring(
                                &ctx,
                                Id::unique("mine_hdr_gear_rot"),
                                state.settings_gear_angle
                                    + if set_resp.is_pointer_button_down_on() || set_resp.hovered()
                                    {
                                        0.75
                                    } else {
                                        0.0
                                    },
                                SpringSpec::GENTLE_ENTRANCE,
                            );
                            ui.painter().circle_filled(
                                set_slot.center(),
                                21.0 * set_sc,
                                theme.surface_container_high,
                            );
                            paint_icon_rotated(
                                ui.painter(),
                                set_slot.center(),
                                19.0 * set_sc,
                                Icon::Settings,
                                gear_rot,
                                theme.on_surface_variant,
                            );
                            if set_resp.clicked() {
                                state.navigate(Route::Settings);
                            }
                            ui.add_space(8.0);
                            if icon_button(
                                ui,
                                42.0,
                                Icon::Search,
                                19.0,
                                theme.surface_container_high,
                                theme.on_surface_variant,
                            )
                            .clicked()
                            {
                                state.navigate(Route::Search);
                            }
                        });
                    });

                    ui.add_space(16.0);

                    // Segmented Account Cards
                    ui.spacing_mut().item_spacing.y = 3.0;

                    // Account Card 1
                    egui::Frame::new()
                        .fill(theme.surface_container_low)
                        .corner_radius(segmented_item_radius(0, 2, 24, 6))
                        .inner_margin(Margin::symmetric(14, 14))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                let (badge_rect, _) =
                                    ui.allocate_exact_size(vec2(46.0, 46.0), Sense::hover());
                                paint_scallop(
                                    ui.painter(),
                                    badge_rect.center(),
                                    22.5,
                                    19.2,
                                    4,
                                    0.39,
                                    theme.primary_container,
                                );
                                paint_icon(
                                    ui.painter(),
                                    badge_rect.center(),
                                    20.0,
                                    Icon::Cloud,
                                    theme.on_primary_container,
                                );
                                ui.add_space(6.0);
                                let info_w = (ui.available_width() - 90.0).max(100.0);
                                ui.vertical(|ui| {
                                    ui.set_max_width(info_w);
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    if let Some(acc) = &state.netease_account {
                                        bold_label(ui, &acc.nickname, 16.0, theme.on_surface);
                                        let vip = if acc.vip_type > 0 { "VIP · " } else { "" };
                                        ui.label(
                                            RichText::new(format!(
                                                "{vip}{} {}",
                                                state.netease_playlists.len(),
                                                state.t("个歌单", "playlists")
                                            ))
                                            .size(12.2)
                                            .color(theme.on_surface_variant),
                                        );
                                    } else {
                                        bold_label(
                                            ui,
                                            state.t("网易云音乐", "NetEase Cloud Music"),
                                            16.0,
                                            theme.on_surface,
                                        );
                                        ui.label(
                                            RichText::new(state.t(
                                                "同步歌单、每日推荐与高品音源",
                                                "Sync playlists & lossless audio",
                                            ))
                                            .size(12.0)
                                            .color(theme.on_surface_variant),
                                        );
                                    }
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if state.netease_account.is_some() {
                                        if filled_pill_button(
                                            ui,
                                            state.t("进入", "Open"),
                                            None,
                                            theme.secondary_container,
                                            theme.on_secondary_container,
                                        )
                                        .clicked()
                                        {
                                            state.navigate(Route::NeteaseHub);
                                        }
                                    } else if filled_pill_button(
                                        ui,
                                        state.t("登录", "Sign In"),
                                        None,
                                        theme.primary,
                                        theme.on_primary,
                                    )
                                    .clicked()
                                    {
                                        state.show_netease_login_dialog = true;
                                        state.start_netease_qr_login();
                                    }
                                });
                            });
                        });

                    // Account Card 2
                    egui::Frame::new()
                        .fill(theme.surface_container_low)
                        .corner_radius(segmented_item_radius(1, 2, 24, 6))
                        .inner_margin(Margin::symmetric(14, 14))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                let (badge_rect, _) =
                                    ui.allocate_exact_size(vec2(46.0, 46.0), Sense::hover());
                                paint_scallop(
                                    ui.painter(),
                                    badge_rect.center(),
                                    22.5,
                                    19.4,
                                    8,
                                    0.0,
                                    theme.tertiary_container,
                                );
                                paint_icon(
                                    ui.painter(),
                                    badge_rect.center(),
                                    20.0,
                                    Icon::Disc,
                                    theme.on_tertiary_container,
                                );
                                ui.add_space(6.0);
                                let info_w = (ui.available_width() - 90.0).max(100.0);
                                ui.vertical(|ui| {
                                    ui.set_max_width(info_w);
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    if let Some(sess) = &state.qq_session {
                                        bold_label(
                                            ui,
                                            &sess.account.nickname,
                                            16.0,
                                            theme.on_surface,
                                        );
                                        ui.label(
                                            RichText::new(format!(
                                                "{} {}",
                                                state.qq_playlists.len(),
                                                state.t("个歌单", "playlists")
                                            ))
                                            .size(12.2)
                                            .color(theme.on_surface_variant),
                                        );
                                    } else {
                                        bold_label(
                                            ui,
                                            state.t("QQ 音乐", "QQ Music"),
                                            16.0,
                                            theme.on_surface,
                                        );
                                        ui.label(
                                            RichText::new(state.t(
                                                "扫码同步我喜欢与自建歌单",
                                                "QR sign-in for favorites & playlists",
                                            ))
                                            .size(12.0)
                                            .color(theme.on_surface_variant),
                                        );
                                    }
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if state.qq_session.is_some() {
                                        if filled_pill_button(
                                            ui,
                                            state.t("曲库", "Library"),
                                            None,
                                            theme.tertiary_container,
                                            theme.on_tertiary_container,
                                        )
                                        .clicked()
                                        {
                                            state.navigate(Route::QqMusicLibrary);
                                        }
                                    } else if filled_pill_button(
                                        ui,
                                        state.t("登录", "Sign In"),
                                        None,
                                        theme.secondary_container,
                                        theme.on_secondary_container,
                                    )
                                    .clicked()
                                    {
                                        state.show_qq_account_dialog = true;
                                        let method = state.qq_login_ui.method;
                                        state.start_qq_qr_login(method);
                                    }
                                });
                            });
                        });

                    ui.spacing_mut().item_spacing.y = 10.0;
                    ui.add_space(14.0);

                    // Library shortcuts Bento Grid
                    let half = (ui.available_width() - 10.0) * 0.5;
                    let folder_cnt = state.local_folders().len();
                    let src_cnt = state.online_sources.len();
                    let (t_bg, t_fg) = tonal_badge_pair(
                        theme.tertiary_container,
                        theme.tertiary,
                        theme.on_tertiary,
                        theme.on_tertiary_container,
                    );
                    let (s_bg, s_fg) = tonal_badge_pair(
                        theme.secondary_container,
                        theme.secondary,
                        theme.on_secondary,
                        theme.on_secondary_container,
                    );
                    let ns_folders = state.non_shared_card_alpha("mine_folders", &ctx);
                    let ns_sources = state.non_shared_card_alpha("mine_sources", &ctx);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        if let Some((rest_rect, launch_rect)) = bento_tile(
                            ui,
                            half,
                            BentoBadgeShape::Squircle,
                            Icon::Folder,
                            theme.tertiary_container,
                            theme.on_tertiary_container,
                            t_bg,
                            t_fg,
                            state.t("本地文件夹", "Folders"),
                            state.t("按目录浏览", "Browse dirs").to_string(),
                            Some(format!("{folder_cnt}")),
                            hidden_key.as_deref() == Some("mine_folders"),
                            ns_folders,
                        ) {
                            state.navigate_from(
                                Route::LocalFolders,
                                SharedElementOrigin {
                                    card_key: "mine_folders".to_string(),
                                    card_rect: rest_rect,
                                    launch_rect,
                                    corner_radius: 24.0,
                                    container_fill: theme.tertiary_container,
                                    artwork: None,
                                    badge: Some(SharedBadgeHero {
                                        center: pos2(rest_rect.left() + 29.0, rest_rect.top() + 29.0),
                                        radius: 17.5,
                                        shape: SharedBadgeShape::Squircle,
                                        icon: Icon::Folder,
                                        bg: t_bg,
                                        fg: t_fg,
                                        title: state.t("本地文件夹", "Folders").to_string(),
                                        title_pos: pos2(
                                            rest_rect.left() + 14.0,
                                            rest_rect.bottom() - 34.0,
                                        ),
                                        title_size: 14.5,
                                        title_color: theme.on_tertiary_container,
                                    }),
                                },
                            );
                        }
                        if let Some((rest_rect, launch_rect)) = bento_tile(
                            ui,
                            half,
                            BentoBadgeShape::Circle,
                            Icon::Cloud,
                            theme.secondary_container,
                            theme.on_secondary_container,
                            s_bg,
                            s_fg,
                            state.t("扩展音源", "Online Sources"),
                            state.t("直链与歌单", "Direct & M3U").to_string(),
                            Some(format!("{src_cnt}")),
                            hidden_key.as_deref() == Some("mine_sources"),
                            ns_sources,
                        ) {
                            state.navigate_from(
                                Route::OnlineSources,
                                SharedElementOrigin {
                                    card_key: "mine_sources".to_string(),
                                    card_rect: rest_rect,
                                    launch_rect,
                                    corner_radius: 24.0,
                                    container_fill: theme.secondary_container,
                                    artwork: None,
                                    badge: Some(SharedBadgeHero {
                                        center: pos2(rest_rect.left() + 29.0, rest_rect.top() + 29.0),
                                        radius: 17.5,
                                        shape: SharedBadgeShape::Circle,
                                        icon: Icon::Cloud,
                                        bg: s_bg,
                                        fg: s_fg,
                                        title: state.t("扩展音源", "Online Sources").to_string(),
                                        title_pos: pos2(
                                            rest_rect.left() + 14.0,
                                            rest_rect.bottom() - 34.0,
                                        ),
                                        title_size: 14.5,
                                        title_color: theme.on_secondary_container,
                                    }),
                                },
                            );
                        }
                    });

                    // User-created Playlists
                    ui.add_space(20.0);
                    if section_header(
                        ui,
                        state.t("自建歌单", "My Playlists"),
                        Some(state.t("+ 新建", "+ New")),
                        theme,
                    ) {
                        state.new_playlist_name.clear();
                        state.show_create_playlist_dialog = true;
                    }
                    ui.add_space(8.0);
                    if state.user_playlists.is_empty() {
                        card_frame(theme, 22).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new(state.t(
                                    "还没有自建歌单，点击右上角「+ 新建」创建。",
                                    "No playlists yet. Tap '+ New' to create one.",
                                ))
                                .size(13.0)
                                .color(theme.on_surface_variant),
                            );
                        });
                    } else {
                        let pls = state.user_playlists.clone();
                        let len = pls.len();
                        ui.spacing_mut().item_spacing.y = 3.0;
                        for (idx, pl) in pls.iter().enumerate() {
                            let (rect, resp) = ui.allocate_exact_size(
                                vec2(ui.available_width(), 62.0),
                                Sense::click(),
                            );
                            let bg = if resp.hovered() {
                                theme.surface_container
                            } else {
                                theme.surface_container_low
                            };
                            ui.painter().rect_filled(
                                rect,
                                segmented_item_radius(idx, len, 22, 6),
                                bg,
                            );
                            let icon_rect = Rect::from_center_size(
                                pos2(rect.left() + 31.0, rect.center().y),
                                vec2(42.0, 42.0),
                            );
                            ui.painter().rect_filled(
                                icon_rect,
                                CornerRadius::same(14),
                                theme.primary_container,
                            );
                            paint_icon(
                                ui.painter(),
                                icon_rect.center(),
                                18.0,
                                Icon::Queue,
                                theme.on_primary_container,
                            );
                            paint_medium_text(
                                ui.painter(),
                                pos2(rect.left() + 64.0, rect.center().y - 9.0),
                                Align2::LEFT_CENTER,
                                &pl.name,
                                15.0,
                                theme.on_surface,
                            );
                            ui.painter().text(
                                pos2(rect.left() + 64.0, rect.center().y + 10.5),
                                Align2::LEFT_CENTER,
                                format!(
                                    "{} {}",
                                    pl.track_ids.len(),
                                    state.t("首歌曲", "tracks")
                                ),
                                font_regular(12.0),
                                theme.on_surface_variant,
                            );
                            paint_icon(
                                ui.painter(),
                                pos2(rect.right() - 18.0, rect.center().y),
                                14.0,
                                Icon::ChevronRight,
                                theme.on_surface_variant,
                            );
                            if resp.clicked() {
                                state.navigate_from(
                                    Route::UserPlaylistDetail(pl.id.clone()),
                                    SharedElementOrigin {
                                        card_key: format!("mine_user_pl_{}", pl.id),
                                        card_rect: rect,
                                        launch_rect: rect,
                                        corner_radius: 18.0,
                                        container_fill: theme.surface_container_low,
                                        artwork: None,
                                        badge: Some(SharedBadgeHero {
                                            center: icon_rect.center(),
                                            radius: 21.0,
                                            shape: SharedBadgeShape::Squircle,
                                            icon: Icon::Queue,
                                            bg: theme.primary_container,
                                            fg: theme.on_primary_container,
                                            title: pl.name.clone(),
                                            title_pos: pos2(rect.left() + 64.0, rect.center().y - 9.0),
                                            title_size: 15.0,
                                            title_color: theme.on_surface,
                                        }),
                                    },
                                );
                            }
                        }
                        ui.spacing_mut().item_spacing.y = 10.0;
                    }

                    // Cloud Playlists preview
                    if !state.netease_playlists.is_empty() {
                        ui.add_space(20.0);
                        if section_header(
                            ui,
                            state.t("云端歌单", "Cloud Playlists"),
                            Some(state.t("全部", "See All")),
                            theme,
                        ) {
                            state.navigate(Route::NeteaseHub);
                        }
                        ui.add_space(8.0);
                        let ncm_pls: Vec<_> =
                            state.netease_playlists.iter().take(6).cloned().collect();
                        let len = ncm_pls.len();
                        ui.spacing_mut().item_spacing.y = 3.0;
                        for (idx, pl) in ncm_pls.iter().enumerate() {
                            let (rect, resp) = ui.allocate_exact_size(
                                vec2(ui.available_width(), 64.0),
                                Sense::click(),
                            );
                            let bg = if resp.hovered() {
                                theme.surface_container
                            } else {
                                theme.surface_container_low
                            };
                            ui.painter().rect_filled(
                                rect,
                                segmented_item_radius(idx, len, 22, 6),
                                bg,
                            );
                            let cover = Rect::from_center_size(
                                pos2(rect.left() + 33.0, rect.center().y),
                                vec2(46.0, 46.0),
                            );
                            paint_artwork_rect(
                                ui,
                                cover,
                                14.0,
                                pl.cover_url.as_deref(),
                                None,
                                None,
                                palette_for_seed(&pl.name),
                                &mut state.artwork,
                            );
                            let tw = (rect.width() - 98.0).max(60.0);
                            let t_str =
                                truncate_to_width(ui.painter(), &pl.name, font_medium(15.0), tw);
                            paint_medium_text(
                                ui.painter(),
                                pos2(cover.right() + 12.0, rect.center().y - 9.0),
                                Align2::LEFT_CENTER,
                                &t_str,
                                15.0,
                                theme.on_surface,
                            );
                            ui.painter().text(
                                pos2(cover.right() + 12.0, rect.center().y + 10.5),
                                Align2::LEFT_CENTER,
                                format!(
                                    "{} {} · {}",
                                    pl.track_count,
                                    state.t("首", "tracks"),
                                    pl.creator_name
                                ),
                                font_regular(12.0),
                                theme.on_surface_variant,
                            );
                            paint_icon(
                                ui.painter(),
                                pos2(rect.right() - 18.0, rect.center().y),
                                14.0,
                                Icon::ChevronRight,
                                theme.on_surface_variant,
                            );
                            if resp.clicked() {
                                state.load_netease_playlist_tracks(pl);
                                state.navigate_from(
                                    Route::NeteasePlaylistDetail(pl.clone()),
                                    SharedElementOrigin {
                                        card_key: format!("mine_ncm_pl_{}", pl.id),
                                        card_rect: rect,
                                        launch_rect: rect,
                                        corner_radius: 18.0,
                                        container_fill: theme.surface_container_low,
                                        artwork: Some(SharedArtworkHero {
                                            rect: cover,
                                            launch_rect: cover,
                                            radius: 14.0,
                                            cover_url: pl.cover_url.clone(),
                                            track_uri: None,
                                            file_path: None,
                                            palette: palette_for_seed(&pl.name),
                                        }),
                                        badge: None,
                                    },
                                );
                            }
                        }
                        ui.spacing_mut().item_spacing.y = 10.0;
                    }

                    ui.add_space(bottom_pad);
                });
        });
}

#[derive(Clone, Copy)]
enum BentoBadgeShape {
    Squircle,
    Circle,
}

#[allow(clippy::too_many_arguments)]
fn bento_tile(
    ui: &mut Ui,
    width: f32,
    shape: BentoBadgeShape,
    icon: Icon,
    container_bg: Color32,
    container_fg: Color32,
    badge_bg: Color32,
    badge_fg: Color32,
    title: &str,
    sub: String,
    count: Option<String>,
    hidden: bool,
    non_shared_alpha: f32,
) -> Option<(Rect, Rect)> {
    let (slot, resp) = ui.allocate_exact_size(vec2(width, 108.0), Sense::click());
    let sc = animate_spring(
        ui.ctx(),
        resp.id.with("bento_sc"),
        if resp.is_pointer_button_down_on() {
            0.955
        } else {
            1.0
        },
        SpringSpec::FAST_SPATIAL,
    );
    let rect = Rect::from_center_size(slot.center(), slot.size() * sc);
    if !hidden {
    let fill = if resp.is_pointer_button_down_on() {
        container_bg.gamma_multiply(0.94)
    } else {
        container_bg
    };
    ui.painter()
        .rect_filled(rect, CornerRadius::same(24), fill);

    let badge_center = pos2(rect.left() + 29.0, rect.top() + 29.0);
    match shape {
        BentoBadgeShape::Squircle => {
            let r = Rect::from_center_size(badge_center, vec2(35.0, 35.0));
            ui.painter()
                .rect_filled(r, CornerRadius::same(12), badge_bg);
        }
        BentoBadgeShape::Circle => {
            ui.painter().circle_filled(badge_center, 17.5, badge_bg);
        }
    }
    paint_icon(ui.painter(), badge_center, 16.0, icon, badge_fg);

    // Top-right expressive count numeral (non-shared -> fades in smoothly)
    if non_shared_alpha > 0.02 {
    if let Some(cnt) = count {
        paint_bold_text(
            ui.painter(),
            pos2(rect.right() - 14.0, rect.top() + 29.0),
            Align2::RIGHT_CENTER,
            &cnt,
            18.0,
            container_fg.gamma_multiply(0.55 * non_shared_alpha),
        );
    }
    }

    let tw = (rect.width() - 26.0).max(40.0);
    let t_str = truncate_to_width(ui.painter(), title, font_medium(14.5), tw);
    paint_bold_text(
        ui.painter(),
        pos2(rect.left() + 14.0, rect.bottom() - 34.0),
        Align2::LEFT_CENTER,
        &t_str,
        14.5,
        container_fg,
    );
    if non_shared_alpha > 0.02 {
    let s_str = truncate_to_width(ui.painter(), &sub, font_regular(11.5), tw);
    ui.painter().text(
        pos2(rect.left() + 14.0, rect.bottom() - 15.5),
        Align2::LEFT_CENTER,
        s_str,
        font_regular(11.5),
        container_fg.gamma_multiply(0.72 * non_shared_alpha),
    );
    }
    }
    resp.clicked().then_some((slot, rect))
}
