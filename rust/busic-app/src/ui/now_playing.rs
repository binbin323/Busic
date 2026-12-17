use busic_core::model::{
    AudioTrack, PlayMode, SleepTimerOption, find_active_line_index, format_duration_ms,
};
use egui::{
    Align2, Color32, CornerRadius, Id, Mesh, Order, Pos2, Rect, Sense, Shape, TextureHandle, Ui,
    UiBuilder, pos2, vec2,
};

use crate::state::{AutoMixVisualTransition, BusicState, NowPlayingPage};
use crate::ui::components::{
    MiniPlayerAnchor, lerp_color, paint_artwork_rect, paint_bold_text, paint_dissolving_artwork,
    paint_dissolving_text, paint_medium_text, resolve_mini_player_anchor, truncate_to_width,
};
use crate::ui::icons::{Icon, paint_icon};
use crate::ui::lyrics_stage::{
    lyrics_progress_bar_rect_id, prewarm_lyrics_layout_cache, show_lyrics_stage,
};
use crate::ui::motion::{
    DissolveWeights, SpringSpec, advance_phase, animate_spring, animate_spring_from,
    automix_dissolve_weights, automix_waveform_morph_state, lerp_rect, peek_phase,
    set_spring_state, smoothstep,
};
use crate::ui::shapes::{
    paint_acoustic_waveform_progress_scaled, paint_elevation_shadow, paint_fluid_mesh_rounded,
    paint_rounded_progress_wash, paint_scallop, track_waveform_seed,
};
use crate::ui::theme::{
    BusicTheme, FluidBackgroundPalette, StageColors, font_bold, font_medium, font_regular,
};

const NP_OPEN_SPRING: SpringSpec = SpringSpec {
    stiffness: 230.0,
    damping_ratio: 0.90,
};

#[derive(Debug, Clone, Copy, Default)]
struct DismissGestureState {
    armed: bool,
    dragging: bool,
    start_pos: Pos2,
    last_y: f32,
    last_time: f64,
    offset_y: f32,
    velocity_y: f32,
    /// True on the exact release frame of a dismiss drag to suppress stray button/cover clicks.
    just_released: bool,
}

#[derive(Debug, Clone, Copy, Default)]
struct PageSwipeGestureState {
    armed: bool,
    start_pos: Pos2,
    last_x: f32,
    last_time: f64,
    velocity_x: f32,
    /// Keeps stray clicks suppressed on the new page until the swiping finger lifts.
    suppress_until_release: bool,
}

#[inline]
fn np_page_swipe_id() -> Id {
    Id::unique("m3e_np_page_swipe_gesture")
}

/// Axis-locked horizontal swipe to switch smoothly between Cover and Lyrics:
/// - Swipe left on Cover -> Lyrics
/// - Swipe right on Lyrics -> Cover
/// Respects Android edge-back margins, waveform/progress scrubbers, vertical scrolling, and pull-down dismiss.
fn step_page_swipe_gesture(
    ctx: &egui::Context,
    screen: Rect,
    state: &mut BusicState,
    settled: bool,
    dismiss_active: bool,
) -> bool {
    let mut sg = ctx.data(|d| {
        d.get_temp::<PageSwipeGestureState>(np_page_swipe_id())
            .unwrap_or_default()
    });

    let (now_s, primary_pressed, primary_down, any_released, interact_pos) = ctx.input(|i| {
        (
            i.time,
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.pointer.any_released(),
            i.pointer.interact_pos(),
        )
    });

    let can_swipe = settled
        && !dismiss_active
        && !state.show_now_playing_menu
        && !state.lyrics_selection_mode
        && !state.show_queue_sheet
        && !state.show_sleep_timer_sheet
        && !state.show_stem_mixer_sheet
        && !state.show_lyrics_settings_sheet
        && !state.show_lyrics_search_sheet
        && state.add_to_playlist_target.is_none()
        && state.seek_drag_ms.is_none();

    if !can_swipe {
        sg.armed = false;
    }

    if sg.suppress_until_release && !primary_down {
        sg.suppress_until_release = false;
        ctx.data_mut(|d| d.insert_temp(np_page_swipe_id(), sg));
        return true;
    }

    if can_swipe && !sg.suppress_until_release && primary_pressed {
        if let Some(pos) = interact_pos {
            let inside_safe_x = pos.x > screen.left() + 20.0 && pos.x < screen.right() - 20.0;
            let in_wave = ctx
                .data(|d| d.get_temp::<Rect>(np_waveform_rect_id()))
                .is_some_and(|r| r.expand2(vec2(14.0, 22.0)).contains(pos));
            let in_lyrics_bar = ctx
                .data(|d| d.get_temp::<Rect>(lyrics_progress_bar_rect_id()))
                .filter(|r| r.is_positive())
                .is_some_and(|r| r.expand2(vec2(14.0, 22.0)).contains(pos));
            if inside_safe_x && !in_wave && !in_lyrics_bar {
                sg.armed = true;
                sg.start_pos = pos;
                sg.last_x = pos.x;
                sg.last_time = now_s;
                sg.velocity_x = 0.0;
            }
        }
    }

    let mut triggered = false;
    if sg.armed {
        if let Some(pos) = interact_pos {
            let dx = pos.x - sg.start_pos.x;
            let dy = pos.y - sg.start_pos.y;
            let dt = (now_s - sg.last_time) as f32;
            if dt > 0.001 && dt < 0.15 {
                let inst_vx = (pos.x - sg.last_x) / dt;
                sg.velocity_x = sg.velocity_x * 0.55 + inst_vx * 0.45;
            }
            sg.last_x = pos.x;
            sg.last_time = now_s;

            if dy.abs() > 16.0 && dy.abs() > dx.abs() * 0.85 {
                // Vertical scroll / pull-down dominates -> yield immediately
                sg.armed = false;
            } else {
                let want_lyrics = state.now_playing_page == NowPlayingPage::Cover
                    && ((dx <= -56.0 && dx.abs() > dy.abs() * 1.45)
                        || (any_released
                            && dx <= -36.0
                            && sg.velocity_x <= -220.0
                            && dx.abs() > dy.abs() * 1.35));
                let want_cover = state.now_playing_page == NowPlayingPage::Lyrics
                    && ((dx >= 56.0 && dx.abs() > dy.abs() * 1.45)
                        || (any_released
                            && dx >= 36.0
                            && sg.velocity_x >= 220.0
                            && dx.abs() > dy.abs() * 1.35));

                if want_lyrics {
                    state.now_playing_page = NowPlayingPage::Lyrics;
                    state.show_now_playing_menu = false;
                    sg.armed = false;
                    sg.suppress_until_release = primary_down && !any_released;
                    triggered = true;
                    ctx.request_repaint();
                } else if want_cover {
                    state.now_playing_page = NowPlayingPage::Cover;
                    state.show_now_playing_menu = false;
                    state.clear_lyrics_selection();
                    sg.armed = false;
                    sg.suppress_until_release = primary_down && !any_released;
                    triggered = true;
                    ctx.request_repaint();
                }
            }
        }
        if !primary_down || any_released {
            sg.armed = false;
        }
    }

    ctx.data_mut(|d| d.insert_temp(np_page_swipe_id(), sg));
    triggered || sg.suppress_until_release
}

#[inline]
fn np_open_spring_id() -> Id {
    Id::unique("m3e_np_open_spring")
}

#[inline]
fn np_dismiss_gesture_id() -> Id {
    Id::unique("m3e_np_dismiss_gesture")
}

#[inline]
fn np_effective_t_id() -> Id {
    Id::unique("m3e_np_effective_open_t")
}

#[inline]
fn np_waveform_rect_id() -> Id {
    Id::unique("m3e_np_waveform_exclude_rect")
}

fn compute_dismiss_travel_h(ctx: &egui::Context, state: &BusicState) -> f32 {
    let screen = ctx.content_rect();
    let show_nav = state.route_stack.len() == 1;
    let outer_pad = if show_nav { 6.0 } else { 0.0 };
    let nav_h = if show_nav { 44.0 } else { 0.0 };
    let gap_h = if show_nav { 5.0 } else { 0.0 };
    let dock_h = outer_pad * 2.0 + 70.0 + gap_h + nav_h;
    let mini_top = screen.bottom() - state.insets.bottom - 10.0 - dock_h + outer_pad;
    (mini_top - screen.top()).max(260.0)
}

/// Integrates the continuous Now Playing openness `0.0..=1.0` together with an unclipped,
/// 1:1 fingertip-locked downward dismiss gesture state machine so dragging never hits a
/// wall or loses tracking inside shrinking clip rects.
pub fn step_now_playing_open_progress(ctx: &egui::Context, state: &mut BusicState) -> f32 {
    let has_track = state.playback.current_track.is_some();
    if !has_track {
        ctx.data_mut(|d| {
            d.insert_temp(np_dismiss_gesture_id(), DismissGestureState::default());
            d.insert_temp(np_effective_t_id(), 0.0f32);
        });
        set_spring_state(ctx, np_open_spring_id(), 0.0, 0.0);
        return 0.0;
    }

    let screen = ctx.content_rect();
    let travel_h = compute_dismiss_travel_h(ctx, state);
    let mut g = ctx.data(|d| {
        d.get_temp::<DismissGestureState>(np_dismiss_gesture_id())
            .unwrap_or_default()
    });
    g.just_released = false;

    let (now_s, primary_pressed, primary_down, any_released, interact_pos) = ctx.input(|i| {
        (
            i.time,
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.pointer.any_released(),
            i.pointer.interact_pos(),
        )
    });

    let can_arm = state.show_now_playing
        && !state.show_now_playing_menu
        && !state.lyrics_selection_mode
        && !state.show_queue_sheet
        && !state.show_sleep_timer_sheet
        && !state.show_stem_mixer_sheet
        && !state.show_lyrics_settings_sheet
        && !state.show_lyrics_search_sheet
        && state.add_to_playlist_target.is_none()
        && state.seek_drag_ms.is_none();

    if !can_arm && !g.dragging {
        g.armed = false;
    }

    // 1. Arm gesture on pointer down in an eligible region (Cover stage except waveform bar;
    //    Lyrics stage top header so lyrics vertical scrolling stays 100% untouched).
    if can_arm && !g.dragging && primary_pressed {
        if let Some(pos) = interact_pos {
            let prev_t = ctx.data(|d| d.get_temp::<f32>(np_effective_t_id()).unwrap_or(0.0));
            if prev_t >= 0.72 {
                let top_pad = state.insets.top.max(12.0) + 6.0;
                let header_bottom = screen.top() + top_pad + 72.0;
                let in_eligible_zone = if state.now_playing_page == NowPlayingPage::Lyrics {
                    pos.y <= header_bottom
                } else {
                    let wave_excl = ctx
                        .data(|d| d.get_temp::<Rect>(np_waveform_rect_id()))
                        .map(|r| r.expand2(vec2(12.0, 18.0)));
                    !wave_excl.is_some_and(|r| r.contains(pos))
                };
                if in_eligible_zone {
                    g.armed = true;
                    g.start_pos = pos;
                    g.last_y = pos.y;
                    g.last_time = now_s;
                    g.offset_y = 0.0;
                    g.velocity_y = 0.0;
                }
            }
        }
    }

    // 2. Promote armed gesture to live 1:1 dismiss drag once clear downward motion exceeds slop
    if g.armed && !g.dragging {
        if !primary_down || any_released || !can_arm {
            g.armed = false;
        } else if let Some(pos) = interact_pos {
            let dx = pos.x - g.start_pos.x;
            let dy = pos.y - g.start_pos.y;
            if dy > 10.0 && dy > dx.abs() * 1.25 {
                g.dragging = true;
                g.armed = false;
                g.start_pos = pos;
                g.last_y = pos.y;
                g.last_time = now_s;
                g.offset_y = 0.0;
                g.velocity_y = 0.0;
            } else if dx.abs() > 14.0 || dy < -10.0 {
                g.armed = false;
            }
        }
    }

    // 3. Drive 1:1 fingertip tracking while dragging, or hand off smoothly to spring on release
    let eff_t = if g.dragging {
        if primary_down && !any_released && state.show_now_playing {
            if let Some(pos) = interact_pos {
                let dt = (now_s - g.last_time) as f32;
                if dt > 0.001 && dt < 0.15 {
                    let inst_v = (pos.y - g.last_y) / dt;
                    g.velocity_y = g.velocity_y * 0.55 + inst_v * 0.45;
                }
                g.last_y = pos.y;
                g.last_time = now_s;
                g.offset_y = (pos.y - g.start_pos.y).max(0.0);
            }
            ctx.request_repaint();
            (1.0 - g.offset_y / travel_h).clamp(0.0, 1.0)
        } else {
            // Finger lifted (or touch cancelled): commit dismiss or spring cleanly back open!
            let cur_t = (1.0 - g.offset_y / travel_h).clamp(0.0, 1.0);
            let dismiss_dist = (travel_h * 0.16).clamp(72.0, 128.0);
            let should_dismiss = (g.offset_y > dismiss_dist && g.velocity_y > -380.0)
                || (g.velocity_y > 380.0 && g.offset_y > 20.0);
            let vel_y = g.velocity_y;

            g = DismissGestureState {
                just_released: true,
                ..Default::default()
            };

            if should_dismiss {
                let spring_v = if cur_t <= 0.01 {
                    0.0
                } else {
                    -(vel_y / travel_h).clamp(1.6, 7.5)
                };
                set_spring_state(ctx, np_open_spring_id(), cur_t, spring_v);
                state.show_now_playing = false;
                state.show_now_playing_menu = false;
                state.clear_lyrics_selection();
            } else {
                let spring_v = (-vel_y / travel_h).clamp(-1.8, 3.0);
                set_spring_state(ctx, np_open_spring_id(), cur_t, spring_v);
            }
            cur_t
        }
    } else {
        let target = if state.show_now_playing { 1.0 } else { 0.0 };
        animate_spring_from(ctx, np_open_spring_id(), 0.0, target, NP_OPEN_SPRING).clamp(0.0, 1.0)
    };

    ctx.data_mut(|d| {
        d.insert_temp(np_dismiss_gesture_id(), g);
        d.insert_temp(np_effective_t_id(), eff_t);
    });
    eff_t
}

/// Returns `true` only when Now Playing fully covers the viewport so underlying Home animations
/// stay visible throughout the expand/collapse container transform and pause only once opaque.
pub fn is_now_playing_fully_opaque(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<f32>(np_effective_t_id()).unwrap_or(0.0)) >= 0.994
}

pub fn show_now_playing_overlay(
    ctx: &egui::Context,
    state: &mut BusicState,
    theme: &BusicTheme,
    open_t: f32,
) {
    let Some(track) = state.playback.current_track.clone() else {
        state.show_now_playing = false;
        state.show_now_playing_menu = false;
        return;
    };

    let t = open_t.clamp(0.0, 1.0);
    if t <= 0.004 && !state.show_now_playing {
        return;
    }

    let screen = ctx.content_rect();
    let now_s = ctx.input(|i| i.time);
    let time_s = now_s as f32;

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

    // Resolve and smoothly cross-fade the multi-color cover-extracted fluid palette across tracks.
    // IMPORTANT: Never call `ctx.request_repaint()` inside `ctx.data_mut(...)` (egui's Context
    // RwLock is non-reentrant and would deadlock the UI thread on track changes!).
    #[derive(Clone, Copy)]
    struct FluidPaletteTransition {
        from: FluidBackgroundPalette,
        target: FluidBackgroundPalette,
        current: FluidBackgroundPalette,
        start_time: f64,
    }
    let target_fluid = state.current_track_fluid_palette(ctx, theme.dark);
    let sc = theme.stage_colors();
    let fluid_mem_id = Id::unique("m3e_np_fluid_palette_state");
    let (fluid_palette, fluid_palette_morphing) = ctx.data_mut(|d| {
        if let Some(mut tr) = d.get_temp::<FluidPaletteTransition>(fluid_mem_id) {
            if tr.target != target_fluid {
                tr.from = tr.current;
                tr.target = target_fluid;
                tr.start_time = now_s;
            }
            let elapsed = ((now_s - tr.start_time) as f32).max(0.0);
            let frac = (elapsed / 0.65).clamp(0.0, 1.0);
            let eased = 1.0 - (1.0 - frac).powi(3);
            tr.current = if frac >= 1.0 {
                tr.target
            } else {
                tr.from.lerp(&tr.target, eased)
            };
            d.insert_temp(fluid_mem_id, tr);
            (tr.current, frac < 1.0)
        } else {
            let tr = FluidPaletteTransition {
                from: target_fluid,
                target: target_fluid,
                current: target_fluid,
                start_time: now_s,
            };
            d.insert_temp(fluid_mem_id, tr);
            (target_fluid, false)
        }
    });
    if fluid_palette_morphing {
        ctx.request_repaint();
    }

    // Continuous gentle drift phase for the enlarged blurred cover backdrop
    let bg_phase = advance_phase(
        ctx,
        Id::unique("m3e_np_fluid_phase"),
        if state.playback.is_playing {
            0.34
        } else {
            0.08
        },
    );

    // Resolve and smoothly crossfade the enlarged heavily-blurred album cover across track switches.
    // IMPORTANT: Never call `ctx.request_repaint()` inside `ctx.data_mut(...)`.
    #[derive(Clone)]
    struct BlurredBgTransition {
        from: Option<(TextureHandle, f32)>,
        target: Option<(TextureHandle, f32)>,
        start_time: f64,
    }
    let target_blur_art = state
        .artwork
        .get_or_load(
            track.album_art_uri.as_deref(),
            Some(track.uri.as_str()),
            track.file_path.as_deref(),
            ctx,
        )
        .map(|art| (art.blurred_texture.clone(), art.average_luma));
    let blur_mem_id = Id::unique("m3e_np_blurred_bg_state");
    let (blur_from, blur_target, blur_mix, blur_morphing) = ctx.data_mut(|d| {
        let target_id = target_blur_art.as_ref().map(|(h, _)| h.id());
        if let Some(mut tr) = d.get_temp::<BlurredBgTransition>(blur_mem_id) {
            let cur_target_id = tr.target.as_ref().map(|(h, _)| h.id());
            if cur_target_id != target_id {
                tr.from = tr.target.clone();
                tr.target = target_blur_art.clone();
                tr.start_time = now_s;
            }
            let elapsed = ((now_s - tr.start_time) as f32).max(0.0);
            let frac = (elapsed / 0.48).clamp(0.0, 1.0);
            let eased = 1.0 - (1.0 - frac).powi(3);
            if frac >= 1.0 {
                tr.from = None;
            }
            let out = (tr.from.clone(), tr.target.clone(), eased, frac < 1.0);
            d.insert_temp(blur_mem_id, tr);
            out
        } else {
            let tr = BlurredBgTransition {
                from: None,
                target: target_blur_art.clone(),
                start_time: now_s - 1.0,
            };
            d.insert_temp(blur_mem_id, tr);
            (None, target_blur_art.clone(), 1.0, false)
        }
    });
    if blur_morphing {
        ctx.request_repaint();
    }

    let gesture = ctx.data(|d| {
        d.get_temp::<DismissGestureState>(np_dismiss_gesture_id())
            .unwrap_or_default()
    });
    let dragging_dismiss = gesture.dragging || gesture.just_released;

    let anchor = resolve_mini_player_anchor(
        ctx,
        screen,
        state.insets.bottom,
        state.route_stack.len() == 1,
        theme,
    );

    let settled = t >= 0.994 && state.show_now_playing && !gesture.dragging;
    let page_swipe_blocking =
        step_page_swipe_gesture(ctx, screen, state, settled, dragging_dismiss);
    let interactive =
        t >= 0.78 && state.show_now_playing && !dragging_dismiss && !page_swipe_blocking;
    let morph_rect = if settled {
        screen
    } else {
        lerp_rect(anchor.mini_rect, screen, t)
    };
    let morph_r = if settled {
        0.0
    } else {
        // Expressive Pixel / M3E sheet corner curve: stays luxuriously rounded (~28-32dp) mid-flight
        // and during interactive pull-down, melting cleanly to 0dp only as it docks into full screen.
        let mid_arc = (t * std::f32::consts::PI).sin().max(0.0);
        let peak_r = (anchor.mini_radius + 10.0 * mid_arc).min(32.0);
        peak_r * (1.0 - smoothstep(0.84, 1.0, t))
    };

    // Smooth Cover <-> Lyrics shared-element morph spring (`0.0 = Cover`, `1.0 = Lyrics`)
    let page_target = if state.now_playing_page == NowPlayingPage::Lyrics {
        1.0
    } else {
        0.0
    };
    let page_t = animate_spring(
        ctx,
        Id::unique("m3e_np_page_morph"),
        page_target,
        SpringSpec::DEFAULT_SPATIAL,
    )
    .clamp(0.0, 1.0);
    let page_morphing = page_t > 0.015 && page_t < 0.985;
    // Disjoint cross-fade avoids overlapping Cover & Lyrics text/tessellation at peak morph speed
    let cover_alpha = smoothstep(0.40, 0.0, page_t);
    let lyrics_alpha = smoothstep(0.40, 0.92, page_t);

    // Disjoint cross-fade ramps prevent any simultaneous ghosting of Mini-Player & Now Playing text
    let np_ui_alpha = if settled {
        1.0
    } else {
        smoothstep(0.30, 0.82, t)
    };
    let mini_chrome_alpha = if settled {
        0.0
    } else {
        smoothstep(0.26, 0.0, t)
    };

    let top_pad = state.insets.top.max(12.0) + 6.0;
    let bot_pad = state.insets.bottom.max(18.0) + 18.0;
    let content_rect = Rect::from_min_max(
        pos2(screen.left() + 22.0, screen.top() + top_pad),
        pos2(screen.right() - 22.0, screen.bottom() - bot_pad),
    );
    let avail_w = content_rect.width().max(200.0);
    let avail_h = content_rect.height().max(360.0);

    // Incrementally warm the lyrics window while settled on Cover so switching to Lyrics is instant
    if settled
        && !page_morphing
        && state.now_playing_page == NowPlayingPage::Cover
        && page_t <= 0.015
    {
        prewarm_lyrics_layout_cache(ctx, state, avail_w);
    }

    // Exact shared geometry anchors for Hero Cover <-> Lyrics Header Mini-Cover
    let top_row_y = content_rect.top() + 14.0;
    let mini_hdr_rect =
        Rect::from_min_size(pos2(content_rect.left(), top_row_y + 1.0), vec2(46.0, 46.0));

    let has_lyric_whisper = state.settings.lyrics_settings.show_cover_preview_lyric
        && current_live_lyric_line(state).is_some();
    let bottom_deck_h = if has_lyric_whisper { 268.0 } else { 238.0 };
    let art_stage_top = top_row_y + 54.0;
    let art_stage_h = (avail_h - (art_stage_top - content_rect.top()) - bottom_deck_h).max(180.0);
    let cover_base = (avail_w * 0.86).min(art_stage_h - 10.0).clamp(180.0, 330.0);
    let cover_scale = animate_spring(
        ctx,
        Id::unique("m3e_np_cover_scale"),
        if state.playback.is_playing { 1.0 } else { 0.92 },
        SpringSpec::DEFAULT_SPATIAL,
    )
    .clamp(0.86, 1.04);
    let draw_sz = cover_base * cover_scale;
    let hero_rect = Rect::from_center_size(
        pos2(content_rect.center().x, art_stage_top + art_stage_h * 0.5),
        vec2(draw_sz, draw_sz),
    );

    // Unified shared artwork flight across BOTH Mini-Player <-> Now Playing AND Cover <-> Lyrics
    let np_art_rect = lerp_rect(hero_rect, mini_hdr_rect, page_t);
    let np_art_r = egui::lerp(32.0f32..=13.0f32, page_t);
    let use_flying_art = !settled || page_morphing;
    let fly_art_rect = lerp_rect(anchor.cover_rect, np_art_rect, t);
    let fly_art_r = egui::lerp(anchor.cover_radius..=np_art_r, t);

    let more_anchor_right = content_rect.right();
    let more_anchor_top = top_row_y + 46.0;

    let np_area_id = Id::unique("busic_now_playing");
    egui::Area::new(np_area_id)
        .order(Order::Middle)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            ui.set_min_size(screen.size());
            ui.set_max_size(screen.size());

            // 0. Smooth background scrim + stray-touch guard while container is expanding/collapsing
            if !settled {
                let scrim_peak = if sc.dark { 152.0 } else { 84.0 };
                let scrim_a = (scrim_peak * smoothstep(0.0, 0.70, t)).round() as u8;
                if scrim_a > 0 {
                    ui.painter().rect_filled(
                        screen,
                        0.0,
                        Color32::from_rgba_unmultiplied(0, 0, 0, scrim_a),
                    );
                }
                if t > 0.14 || gesture.dragging {
                    let _ = ui.interact(screen, Id::unique("np_morph_bg_guard"), Sense::click());
                }

                // Soft floating elevation shadow peaks mid-flight around the morphing rounded card
                let sh_str =
                    egui::lerp(0.95f32..=1.38f32, (t * std::f32::consts::PI).sin().max(0.0));
                paint_elevation_shadow(
                    ui.painter(),
                    morph_rect,
                    morph_r,
                    sh_str,
                    Color32::BLACK,
                    sc.dark,
                );
            }

            // 1. Seamless Container Surface: Mini-Player tonal card -> Enlarged Heavily-Blurred Album Cover
            if settled {
                paint_blurred_cover_backdrop(
                    ui.painter(),
                    screen,
                    screen,
                    0.0,
                    1.0,
                    sc.dark,
                    &fluid_palette,
                    bg_phase,
                    blur_from.as_ref(),
                    blur_target.as_ref(),
                    blur_mix,
                );
            } else {
                ui.painter().rect_filled(
                    morph_rect,
                    CornerRadius::same(morph_r.round().clamp(0.0, 255.0) as u8),
                    anchor.mini_bg,
                );

                // Seamless handoff of the Mini-Player's liquid progress wash on early expand / late collapse
                let wash_a = smoothstep(0.28, 0.0, t);
                if wash_a > 0.01 {
                    let dur_ms = state.playback.duration_ms.max(track.duration_ms).max(0);
                    let prog = if dur_ms > 0 {
                        (state.playback.position_ms.max(0) as f32 / dur_ms as f32).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let wave_phase = peek_phase(ctx, Id::unique("m3e_mini_wave_phase"));
                    paint_rounded_progress_wash(
                        ui.painter(),
                        morph_rect,
                        morph_r,
                        prog,
                        wave_phase,
                        if state.playback.is_playing { 4.5 } else { 0.0 },
                        theme.primary_container.gamma_multiply(wash_a),
                    );
                }

                // Enlarged heavily-blurred album cover smoothly unveiled inside the morphing rounded sheet
                let bg_a = smoothstep(0.02, 0.48, t);
                paint_blurred_cover_backdrop(
                    ui.painter(),
                    morph_rect,
                    screen,
                    morph_r,
                    bg_a,
                    sc.dark,
                    &fluid_palette,
                    bg_phase,
                    blur_from.as_ref(),
                    blur_target.as_ref(),
                    blur_mix,
                );
            }

            // 2. Full-Screen Now Playing UI Content (strictly clipped to `morph_rect`, top chrome
            //    rides cleanly with `morph_rect.top()` and bottom deck rides with `morph_rect.bottom()`!)
            if np_ui_alpha > 0.01 {
                let stage_clip = if settled {
                    screen
                } else {
                    morph_rect.shrink((morph_r * 0.10).min(3.0))
                };
                let eff_top_pad = egui::lerp(12.0f32..=top_pad, t);
                let top_ride_y = if settled {
                    0.0
                } else {
                    (morph_rect.top() - screen.top()) + (eff_top_pad - top_pad)
                };
                let bot_ride_y = if settled {
                    0.0
                } else {
                    morph_rect.bottom() - screen.bottom()
                };
                let mut stage_ui = ui.new_child(UiBuilder::new().max_rect(screen));
                stage_ui.set_clip_rect(stage_clip);
                stage_ui.multiply_opacity(np_ui_alpha);

                let ui = &mut stage_ui;
                let ui_content_rect = Rect::from_min_max(
                    pos2(content_rect.left(), content_rect.top() + top_ride_y),
                    pos2(content_rect.right(), content_rect.bottom() + bot_ride_y),
                );
                let ui_top_row_y = top_row_y + top_ride_y;
                let ui_hero_rect = hero_rect;
                let ui_mini_hdr_rect = mini_hdr_rect.translate(vec2(0.0, top_ride_y));

                // Subtle top drag handle pill
                let handle_center = pos2(ui_content_rect.center().x, ui_content_rect.top() + 3.0);
                ui.painter().rect_filled(
                    Rect::from_center_size(handle_center, vec2(36.0, 4.0)),
                    CornerRadius::same(2),
                    sc.handle,
                );

                let has_active_more_badge = state.stem_config.enabled
                    || state.sleep_timer.active_option != SleepTimerOption::Off;

                // Top Chrome Bar (cross-fades cleanly between Cover chrome and Lyrics track header)
                if cover_alpha > 0.02 {
                    let row_cy = ui_top_row_y + 24.0;
                    let down_rect = Rect::from_center_size(
                        pos2(ui_content_rect.left() + 19.0, row_cy),
                        vec2(38.0, 38.0),
                    );
                    let down_resp = ui.interact(
                        down_rect,
                        Id::unique("np_cover_dismiss"),
                        if interactive && cover_alpha > 0.5 {
                            Sense::click()
                        } else {
                            Sense::hover()
                        },
                    );
                    let dsc = animate_spring(
                        ctx,
                        Id::unique("np_down_sc"),
                        if down_resp.is_pointer_button_down_on() {
                            0.88
                        } else {
                            1.0
                        },
                        SpringSpec::FAST_SPATIAL,
                    );
                    ui.painter().circle_filled(
                        down_rect.center(),
                        19.0 * dsc,
                        sc.pill_bg.gamma_multiply(cover_alpha),
                    );
                    paint_icon(
                        ui.painter(),
                        down_rect.center(),
                        17.0 * dsc,
                        Icon::ChevronDown,
                        sc.ink.gamma_multiply(cover_alpha),
                    );
                    if interactive && cover_alpha > 0.5 && down_resp.clicked() {
                        state.show_now_playing = false;
                        state.show_now_playing_menu = false;
                        state.clear_lyrics_selection();
                    }

                    // Centered Borderless `封面 | 歌词` Sliding Pill
                    let seg_w = 136.0;
                    let seg_rect = Rect::from_center_size(
                        pos2(ui_content_rect.center().x, row_cy),
                        vec2(seg_w, 34.0),
                    );
                    ui.painter().rect_filled(
                        seg_rect,
                        CornerRadius::same(17),
                        sc.pill_bg.gamma_multiply(cover_alpha),
                    );
                    let half = (seg_w - 6.0) * 0.5;
                    let ind_rect = Rect::from_min_size(
                        pos2(seg_rect.left() + 3.0 + page_t * half, seg_rect.top() + 3.0),
                        vec2(half, 28.0),
                    );
                    ui.painter().rect_filled(
                        ind_rect,
                        CornerRadius::same(14),
                        sc.seg_thumb_bg.gamma_multiply(cover_alpha),
                    );
                    for (i, (page, lbl)) in [
                        (NowPlayingPage::Cover, state.t("封面", "Cover")),
                        (NowPlayingPage::Lyrics, state.t("歌词", "Lyrics")),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        let r = Rect::from_min_size(
                            pos2(
                                seg_rect.left() + 3.0 + i as f32 * half,
                                seg_rect.top() + 3.0,
                            ),
                            vec2(half, 28.0),
                        );
                        let active = state.now_playing_page == page;
                        if active {
                            paint_bold_text(
                                ui.painter(),
                                r.center(),
                                Align2::CENTER_CENTER,
                                lbl,
                                12.8,
                                sc.seg_thumb_fg.gamma_multiply(cover_alpha),
                            );
                        } else {
                            paint_medium_text(
                                ui.painter(),
                                r.center(),
                                Align2::CENTER_CENTER,
                                lbl,
                                12.8,
                                sc.ink.gamma_multiply(0.78 * cover_alpha),
                            );
                        }
                        if interactive
                            && cover_alpha > 0.5
                            && ui
                                .interact(r, Id::unique(("np_seg_tab", i)), Sense::click())
                                .clicked()
                        {
                            state.now_playing_page = page;
                            state.show_now_playing_menu = false;
                            ctx.request_repaint();
                        }
                    }

                    // Top-Right Borderless More `⋯` Button
                    let more_rect = Rect::from_center_size(
                        pos2(ui_content_rect.right() - 19.0, row_cy),
                        vec2(38.0, 38.0),
                    );
                    paint_more_trigger_button(
                        ui,
                        ctx,
                        more_rect,
                        "np_cover_more",
                        if interactive {
                            cover_alpha
                        } else {
                            cover_alpha * 0.45
                        },
                        has_active_more_badge,
                        theme,
                        &sc,
                        state,
                    );
                }

                if lyrics_alpha > 0.02 {
                    let row_cy = ui_top_row_y + 24.0;
                    // Right action trio: Favorite | More `⋯` | Dismiss `⌄`
                    let down_rect = Rect::from_center_size(
                        pos2(ui_content_rect.right() - 18.0, row_cy),
                        vec2(36.0, 36.0),
                    );
                    let more_rect = Rect::from_center_size(
                        pos2(down_rect.left() - 24.0, row_cy),
                        vec2(36.0, 36.0),
                    );
                    let fav_rect = Rect::from_center_size(
                        pos2(more_rect.left() - 24.0, row_cy),
                        vec2(36.0, 36.0),
                    );

                    // Full left header cluster (mini-cover + title + artist) returns smoothly to Cover
                    let back_cluster_rect = Rect::from_min_max(
                        pos2(ui_mini_hdr_rect.left(), row_cy - 24.0),
                        pos2(
                            (fav_rect.left() - 8.0).max(ui_mini_hdr_rect.right()),
                            row_cy + 24.0,
                        ),
                    );
                    let back_cov_resp = ui.interact(
                        back_cluster_rect,
                        Id::unique("np_lyrics_back_cover"),
                        if interactive && lyrics_alpha > 0.5 {
                            Sense::click()
                        } else {
                            Sense::hover()
                        },
                    );
                    let back_press = animate_spring(
                        ctx,
                        Id::unique("np_lyrics_back_press"),
                        if back_cov_resp.is_pointer_button_down_on() {
                            1.0
                        } else {
                            0.0
                        },
                        SpringSpec::FAST_SPATIAL,
                    )
                    .clamp(0.0, 1.0);
                    if back_press > 0.02 {
                        ui.painter().rect_filled(
                            back_cluster_rect.expand2(vec2(6.0, 2.0)),
                            CornerRadius::same(16),
                            sc.pill_bg.gamma_multiply(0.65 * back_press * lyrics_alpha),
                        );
                    }
                    // Shared Mini-Cover landing target on Lyrics header (painted here only when settled)
                    if !use_flying_art && page_t >= 0.985 {
                        paint_hero_artwork(
                            ui,
                            ctx,
                            ui_mini_hdr_rect,
                            13.0,
                            lyrics_alpha,
                            &track,
                            automix_tr.as_ref().zip(automix_dissolve),
                            time_s,
                            state,
                        );
                    }
                    if interactive && lyrics_alpha > 0.5 && back_cov_resp.clicked() {
                        state.now_playing_page = NowPlayingPage::Cover;
                        state.show_now_playing_menu = false;
                        state.clear_lyrics_selection();
                        ctx.request_repaint();
                    }

                    // Track title & artist right beside shared mini cover
                    let tx = ui_mini_hdr_rect.right() + 12.0;
                    let tw = (fav_rect.left() - tx - 8.0).max(40.0);
                    if let (Some(vtr), Some(dw)) = (automix_tr.as_ref(), automix_dissolve) {
                        let hdr_clip = Rect::from_min_max(
                            pos2(tx - 2.0, row_cy - 24.0),
                            pos2(tx + tw + 2.0, row_cy + 24.0),
                        );
                        let hp = ui
                            .painter()
                            .with_clip_rect(hdr_clip.intersect(ui.clip_rect()));
                        let old_t =
                            truncate_to_width(&hp, &vtr.from_track.title, font_bold(15.5), tw);
                        paint_dissolving_text(
                            &hp,
                            pos2(tx, row_cy - 8.5),
                            Align2::LEFT_CENTER,
                            font_bold(15.5),
                            &old_t,
                            sc.ink,
                            0.48,
                            0.88,
                            dw.out_title_alpha * lyrics_alpha,
                            dw.out_title_blur,
                        );
                        let old_a =
                            truncate_to_width(&hp, &vtr.from_track.artist, font_regular(12.4), tw);
                        paint_dissolving_text(
                            &hp,
                            pos2(tx, row_cy + 9.0),
                            Align2::LEFT_CENTER,
                            font_regular(12.4),
                            &old_a,
                            sc.ink.gamma_multiply(0.70),
                            0.0,
                            0.0,
                            dw.out_sub_alpha * lyrics_alpha,
                            dw.out_sub_blur,
                        );
                        let new_t = truncate_to_width(&hp, &track.title, font_bold(15.5), tw);
                        paint_dissolving_text(
                            &hp,
                            pos2(tx, row_cy - 8.5),
                            Align2::LEFT_CENTER,
                            font_bold(15.5),
                            &new_t,
                            sc.ink,
                            0.48,
                            0.88,
                            dw.in_title_alpha * lyrics_alpha,
                            dw.in_title_blur,
                        );
                        let new_a = truncate_to_width(&hp, &track.artist, font_regular(12.4), tw);
                        paint_dissolving_text(
                            &hp,
                            pos2(tx, row_cy + 9.0),
                            Align2::LEFT_CENTER,
                            font_regular(12.4),
                            &new_a,
                            sc.ink.gamma_multiply(0.70),
                            0.0,
                            0.0,
                            dw.in_sub_alpha * lyrics_alpha,
                            dw.in_sub_blur,
                        );
                    } else {
                        let title_s =
                            truncate_to_width(ui.painter(), &track.title, font_bold(15.5), tw);
                        paint_bold_text(
                            ui.painter(),
                            pos2(tx, row_cy - 8.5),
                            Align2::LEFT_CENTER,
                            &title_s,
                            15.5,
                            sc.ink.gamma_multiply(lyrics_alpha),
                        );
                        let artist_s =
                            truncate_to_width(ui.painter(), &track.artist, font_regular(12.4), tw);
                        let artist_g = ui.painter().layout_no_wrap(
                            artist_s,
                            font_regular(12.4),
                            Color32::WHITE,
                        );
                        ui.painter().galley_with_override_text_color(
                            pos2(tx, row_cy + 9.0 - artist_g.size().y * 0.5),
                            artist_g,
                            sc.ink.gamma_multiply(0.70 * lyrics_alpha),
                        );
                    }

                    // Header Favorite Heart
                    let is_fav = state.is_track_favorited(&track);
                    let fav_resp = ui.interact(
                        fav_rect,
                        Id::unique("np_lyrics_hdr_fav"),
                        if interactive && lyrics_alpha > 0.5 {
                            Sense::click()
                        } else {
                            Sense::hover()
                        },
                    );
                    let fsc = animate_spring(
                        ctx,
                        Id::unique("np_lhdr_fav_sc"),
                        if fav_resp.is_pointer_button_down_on() {
                            0.88
                        } else {
                            1.0
                        },
                        SpringSpec::FAST_SPATIAL,
                    );
                    ui.painter().circle_filled(
                        fav_rect.center(),
                        18.0 * fsc,
                        if is_fav {
                            Color32::from_rgba_unmultiplied(
                                theme.heart.r(),
                                theme.heart.g(),
                                theme.heart.b(),
                                ((if sc.dark { 52.0 } else { 36.0 }) * lyrics_alpha) as u8,
                            )
                        } else {
                            sc.pill_bg.gamma_multiply(lyrics_alpha)
                        },
                    );
                    paint_icon(
                        ui.painter(),
                        fav_rect.center(),
                        16.5 * fsc,
                        if is_fav {
                            Icon::HeartFilled
                        } else {
                            Icon::HeartOutline
                        },
                        if is_fav {
                            theme.heart.gamma_multiply(lyrics_alpha)
                        } else {
                            sc.ink.gamma_multiply(lyrics_alpha)
                        },
                    );
                    if interactive && lyrics_alpha > 0.5 && fav_resp.clicked() {
                        state.toggle_favorite(&track);
                    }

                    // Header More `⋯`
                    paint_more_trigger_button(
                        ui,
                        ctx,
                        more_rect,
                        "np_lyrics_more",
                        if interactive {
                            lyrics_alpha
                        } else {
                            lyrics_alpha * 0.45
                        },
                        has_active_more_badge,
                        theme,
                        &sc,
                        state,
                    );

                    // Header Dismiss `⌄`
                    let down_resp = ui.interact(
                        down_rect,
                        Id::unique("np_lyrics_dismiss"),
                        if interactive && lyrics_alpha > 0.5 {
                            Sense::click()
                        } else {
                            Sense::hover()
                        },
                    );
                    let dsc = animate_spring(
                        ctx,
                        Id::unique("np_ldown_sc"),
                        if down_resp.is_pointer_button_down_on() {
                            0.88
                        } else {
                            1.0
                        },
                        SpringSpec::FAST_SPATIAL,
                    );
                    ui.painter().circle_filled(
                        down_rect.center(),
                        18.0 * dsc,
                        sc.pill_bg.gamma_multiply(lyrics_alpha),
                    );
                    paint_icon(
                        ui.painter(),
                        down_rect.center(),
                        16.0 * dsc,
                        Icon::ChevronDown,
                        sc.ink.gamma_multiply(lyrics_alpha),
                    );
                    if interactive && lyrics_alpha > 0.5 && down_resp.clicked() {
                        state.show_now_playing = false;
                        state.show_now_playing_menu = false;
                        state.clear_lyrics_selection();
                    }
                }

                // Cover Stage Body (Hero Artwork + Editorial Info + Waveform + Transport)
                if cover_alpha > 0.02 {
                    let glide_y = page_t * 24.0;
                    if !use_flying_art && page_t <= 0.015 {
                        paint_hero_artwork(
                            ui,
                            ctx,
                            ui_hero_rect,
                            32.0,
                            cover_alpha,
                            &track,
                            automix_tr.as_ref().zip(automix_dissolve),
                            time_s,
                            state,
                        );

                        // Conditional Breeze Stems pill floating gracefully in top-right of cover
                        if state.stem_config.enabled {
                            let badge = state.stem_config.badge_label();
                            let bg_g = ui.painter().layout_no_wrap(
                                badge.to_string(),
                                font_bold(11.8),
                                theme.on_tertiary_container,
                            );
                            let bw = (bg_g.size().x + 30.0).max(68.0);
                            let br = Rect::from_min_size(
                                pos2(ui_hero_rect.right() - bw - 12.0, ui_hero_rect.top() + 12.0),
                                vec2(bw, 26.0),
                            );
                            let bresp =
                                ui.interact(br, Id::unique("np_art_stem_badge"), Sense::click());
                            ui.painter().rect_filled(
                                br,
                                CornerRadius::same(13),
                                theme.tertiary_container.gamma_multiply(0.94 * cover_alpha),
                            );
                            paint_icon(
                                ui.painter(),
                                pos2(br.left() + 13.0, br.center().y),
                                12.0,
                                Icon::Sliders,
                                theme.on_tertiary_container.gamma_multiply(cover_alpha),
                            );
                            paint_bold_text(
                                ui.painter(),
                                pos2(br.left() + 23.0, br.center().y),
                                Align2::LEFT_CENTER,
                                &badge,
                                11.8,
                                theme.on_tertiary_container.gamma_multiply(cover_alpha),
                            );
                            if bresp.clicked() {
                                state.show_stem_mixer_sheet = true;
                            }
                        }

                        // Conditional Sleep Timer pill floating subtly in top-left of cover
                        if state.sleep_timer.active_option != SleepTimerOption::Off {
                            let t_lbl = if state.sleep_timer.stop_after_current_track {
                                state.t("播完本曲", "After Track").to_string()
                            } else {
                                format_duration_ms(
                                    (state.sleep_timer.remaining_seconds as i64) * 1000,
                                )
                            };
                            let tg = ui.painter().layout_no_wrap(
                                t_lbl.clone(),
                                font_bold(11.5),
                                Color32::WHITE,
                            );
                            let tw = (tg.size().x + 30.0).max(68.0);
                            let tr = Rect::from_min_size(
                                pos2(ui_hero_rect.left() + 12.0, ui_hero_rect.top() + 12.0),
                                vec2(tw, 26.0),
                            );
                            let tresp =
                                ui.interact(tr, Id::unique("np_art_timer_badge"), Sense::click());
                            ui.painter().rect_filled(
                                tr,
                                CornerRadius::same(13),
                                Color32::from_rgba_unmultiplied(16, 20, 30, 170),
                            );
                            paint_icon(
                                ui.painter(),
                                pos2(tr.left() + 13.0, tr.center().y),
                                12.0,
                                Icon::Clock,
                                theme.primary_container,
                            );
                            paint_bold_text(
                                ui.painter(),
                                pos2(tr.left() + 23.0, tr.center().y),
                                Align2::LEFT_CENTER,
                                &t_lbl,
                                11.5,
                                Color32::WHITE,
                            );
                            if tresp.clicked() {
                                state.show_sleep_timer_sheet = true;
                            }
                        }
                    }

                    // Tapping hero cover morphs smoothly into Lyrics (downward drag is handled globally 1:1)
                    if interactive && page_t <= 0.05 {
                        let art_resp =
                            ui.interact(hero_rect, Id::unique("np_hero_cover_hit"), Sense::click());
                        if art_resp.clicked() {
                            state.now_playing_page = NowPlayingPage::Lyrics;
                            state.show_now_playing_menu = false;
                            ctx.request_repaint();
                        }
                    }

                    // Bottom Editorial Section (Title + Optional Lyric Whisper + Acoustic Waveform + Transport)
                    // Glides gently downward and yields smoothly as the shared cover flies down toward Mini-Player
                    let deck_fade = if settled {
                        1.0
                    } else {
                        smoothstep(0.46, 0.92, t)
                    };
                    let deck_yield_y = if settled { 0.0 } else { (1.0 - t) * 64.0 };
                    if deck_fade > 0.01 {
                        let deck_rect = Rect::from_min_max(
                            pos2(
                                ui_content_rect.left(),
                                ui_content_rect.bottom() - bottom_deck_h + glide_y + deck_yield_y,
                            ),
                            pos2(
                                ui_content_rect.right(),
                                ui_content_rect.bottom() + glide_y + deck_yield_y,
                            ),
                        );
                        let mut deck_ui = ui.new_child(UiBuilder::new().max_rect(deck_rect));
                        deck_ui.set_clip_rect(stage_clip);
                        deck_ui.multiply_opacity(cover_alpha * deck_fade);
                        paint_cover_bottom_deck(
                            &mut deck_ui,
                            ctx,
                            deck_rect,
                            &track,
                            automix_tr.as_ref().zip(automix_elapsed),
                            state,
                            theme,
                        );
                    }
                }

                // Cinema Lyrics Stage Body
                if lyrics_alpha > 0.02 {
                    let l_glide = (1.0 - lyrics_alpha) * 18.0;
                    let lyrics_rect = Rect::from_min_max(
                        pos2(ui_content_rect.left(), ui_top_row_y + 56.0 + l_glide),
                        pos2(ui_content_rect.right(), ui_content_rect.bottom() + l_glide),
                    );
                    let mut l_ui = ui.new_child(
                        UiBuilder::new()
                            .scope_id(Id::unique("np_lyrics_stage_scope"))
                            .max_rect(lyrics_rect),
                    );
                    l_ui.set_clip_rect(stage_clip);
                    l_ui.multiply_opacity(lyrics_alpha);
                    show_lyrics_stage(&mut l_ui, state, theme);
                }
            }

            // 3. Seamless Mini-Player Chrome Cross-Fade (exact visual match at `t -> 0` so handoff is invisible!)
            if mini_chrome_alpha > 0.01 {
                paint_mini_player_transition_chrome(
                    ui,
                    ctx,
                    morph_rect,
                    fly_art_rect,
                    &anchor,
                    &track,
                    automix_tr.as_ref().zip(automix_elapsed),
                    mini_chrome_alpha,
                    state,
                    theme,
                );
            }

            // 4. Unified Shared Flying Album Artwork (morphs smoothly Mini-Player 40dp <-> Cover 330dp <-> Lyrics 46dp)
            if use_flying_art {
                paint_hero_artwork(
                    ui,
                    ctx,
                    fly_art_rect,
                    fly_art_r,
                    1.0,
                    &track,
                    automix_tr.as_ref().zip(automix_dissolve),
                    time_s,
                    state,
                );
            }
        });

    // Guarantee Now Playing always composites strictly above the bottom dock cradle within `Order::Middle`
    ctx.move_to_top(egui::LayerId::new(Order::Middle, np_area_id));

    // 5. Top-Right Anchored MD3E More Popover Menu (only while Now Playing is open)
    if interactive || state.show_now_playing_menu {
        paint_now_playing_more_menu(
            ctx,
            screen,
            pos2(more_anchor_right, more_anchor_top),
            &track,
            state,
            theme,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_mini_player_transition_chrome(
    ui: &Ui,
    ctx: &egui::Context,
    morph_rect: Rect,
    fly_art_rect: Rect,
    anchor: &MiniPlayerAnchor,
    track: &AudioTrack,
    automix: Option<(&AutoMixVisualTransition, f32)>,
    alpha: f32,
    state: &BusicState,
    theme: &BusicTheme,
) {
    let a = alpha.clamp(0.0, 1.0);
    if a <= 0.01 || morph_rect.height() < 36.0 {
        return;
    }

    let p = ui.painter().with_clip_rect(morph_rect);
    let y_mid = morph_rect.top() + (anchor.mini_rect.height() - 16.0).max(20.0) * 0.5;
    let next_rect =
        Rect::from_center_size(pos2(morph_rect.right() - 22.0, y_mid), vec2(32.0, 36.0));
    let play_rect =
        Rect::from_center_size(pos2(morph_rect.right() - 59.0, y_mid), vec2(36.0, 36.0));

    let tx = (fly_art_rect.right() + 10.0).max(morph_rect.left() + 60.0);
    let tw = (play_rect.left() - tx - 8.0).max(24.0);
    let dur_ms = state.playback.duration_ms.max(track.duration_ms).max(0);
    let pos_ms = state.playback.position_ms.max(0);
    let sub_raw = if dur_ms > 0 {
        format!(
            "{} · {} / {}",
            track.artist,
            format_duration_ms(pos_ms),
            format_duration_ms(dur_ms)
        )
    } else {
        track.artist.clone()
    };
    if let Some((vtr, el)) = automix {
        let dw = automix_dissolve_weights(el);
        let old_t = truncate_to_width(&p, &vtr.from_track.title, font_bold(13.6), tw);
        paint_dissolving_text(
            &p,
            pos2(tx, y_mid - 8.5),
            Align2::LEFT_CENTER,
            font_bold(13.6),
            &old_t,
            theme.on_primary_container,
            0.48,
            0.88,
            dw.out_title_alpha * a,
            dw.out_title_blur,
        );
        let old_s = truncate_to_width(&p, &vtr.from_track.artist, font_regular(11.3), tw);
        paint_dissolving_text(
            &p,
            pos2(tx, y_mid + 8.5),
            Align2::LEFT_CENTER,
            font_regular(11.3),
            &old_s,
            theme.on_primary_container.gamma_multiply(0.74),
            0.0,
            0.0,
            dw.out_sub_alpha * a,
            dw.out_sub_blur,
        );
        let new_t = truncate_to_width(&p, &track.title, font_bold(13.6), tw);
        paint_dissolving_text(
            &p,
            pos2(tx, y_mid - 8.5),
            Align2::LEFT_CENTER,
            font_bold(13.6),
            &new_t,
            theme.on_primary_container,
            0.48,
            0.88,
            dw.in_title_alpha * a,
            dw.in_title_blur,
        );
        let new_s = truncate_to_width(&p, &sub_raw, font_regular(11.3), tw);
        paint_dissolving_text(
            &p,
            pos2(tx, y_mid + 8.5),
            Align2::LEFT_CENTER,
            font_regular(11.3),
            &new_s,
            theme.on_primary_container.gamma_multiply(0.74),
            0.0,
            0.0,
            dw.in_sub_alpha * a,
            dw.in_sub_blur,
        );
    } else {
        let title_s = truncate_to_width(&p, &track.title, font_bold(13.6), tw);
        paint_bold_text(
            &p,
            pos2(tx, y_mid - 8.5),
            Align2::LEFT_CENTER,
            &title_s,
            13.6,
            theme.on_primary_container.gamma_multiply(a),
        );
        let sub_s = truncate_to_width(&p, &sub_raw, font_regular(11.3), tw);
        p.text(
            pos2(tx, y_mid + 8.5),
            Align2::LEFT_CENTER,
            sub_s,
            font_regular(11.3),
            theme.on_primary_container.gamma_multiply(0.74 * a),
        );
    }

    // Matching Play/Pause squircle/circle button
    let play_r: u8 = if state.playback.is_playing { 12 } else { 18 };
    p.rect_filled(
        play_rect,
        CornerRadius::same(play_r),
        theme.primary.gamma_multiply(a),
    );
    paint_icon(
        &p,
        play_rect.center(),
        15.5,
        if state.playback.is_playing {
            Icon::Pause
        } else {
            Icon::Play
        },
        theme.on_primary.gamma_multiply(a),
    );

    // Matching Next Track icon
    paint_icon(
        &p,
        next_rect.center(),
        16.0,
        Icon::Next,
        theme.on_primary_container.gamma_multiply(0.86 * a),
    );

    // Matching Acoustic Micro-Waveform strip along bottom of morphing card
    let wave_rect = Rect::from_min_max(
        pos2(morph_rect.left() + 18.0, morph_rect.bottom() - 15.0),
        pos2(morph_rect.right() - 18.0, morph_rect.bottom() - 4.5),
    );
    let prog = if dur_ms > 0 {
        (pos_ms as f32 / dur_ms as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (wave_seed, wave_prog, wave_v_scale) = if let Some((vtr, el)) = automix {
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
    let wave_phase = peek_phase(ctx, Id::unique("m3e_mini_wave_phase"));
    paint_acoustic_waveform_progress_scaled(
        &p,
        wave_rect,
        wave_seed,
        wave_prog,
        if state.playback.is_playing { 1.0 } else { 0.0 },
        wave_phase,
        theme.primary.gamma_multiply(a),
        theme
            .on_primary_container
            .gamma_multiply((if theme.dark { 0.24 } else { 0.19 }) * a),
        theme.primary.gamma_multiply(a),
        0.0,
        wave_v_scale,
    );
}

#[allow(clippy::too_many_arguments)]
fn paint_more_trigger_button(
    ui: &mut Ui,
    ctx: &egui::Context,
    rect: Rect,
    id_salt: &str,
    alpha: f32,
    has_active_dot: bool,
    theme: &BusicTheme,
    sc: &StageColors,
    state: &mut BusicState,
) {
    let resp = ui.interact(
        rect,
        Id::unique(id_salt),
        if alpha > 0.5 {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let sc_btn = animate_spring(
        ctx,
        Id::unique((id_salt, "sc")),
        if resp.is_pointer_button_down_on() {
            0.88
        } else {
            1.0
        },
        SpringSpec::FAST_SPATIAL,
    );
    let r = rect.width() * 0.5 * sc_btn;
    let fill = if state.show_now_playing_menu {
        sc.accent.gamma_multiply(0.95 * alpha)
    } else {
        sc.pill_bg.gamma_multiply(alpha)
    };
    let fg = if state.show_now_playing_menu {
        sc.on_accent.gamma_multiply(alpha)
    } else {
        sc.ink.gamma_multiply(alpha)
    };
    ui.painter().circle_filled(rect.center(), r, fill);
    paint_icon(
        ui.painter(),
        rect.center(),
        17.0 * sc_btn,
        Icon::MoreDots,
        fg,
    );

    if has_active_dot && !state.show_now_playing_menu {
        let dot_pos = pos2(rect.right() - 5.0, rect.top() + 5.0);
        ui.painter()
            .circle_filled(dot_pos, 4.2, theme.tertiary.gamma_multiply(alpha));
    }

    if alpha > 0.5 && resp.clicked() {
        state.show_now_playing_menu = !state.show_now_playing_menu;
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_hero_artwork(
    ui: &Ui,
    ctx: &egui::Context,
    rect: Rect,
    radius: f32,
    alpha: f32,
    track: &AudioTrack,
    dissolve: Option<(&AutoMixVisualTransition, DissolveWeights)>,
    time_s: f32,
    state: &mut BusicState,
) {
    let fallback_emblem_alpha = if let Some((vtr, dw)) = dissolve {
        let (from_has, to_has) = paint_dissolving_artwork(
            ui,
            rect,
            radius,
            alpha,
            &vtr.from_track,
            track,
            dw,
            false,
            &mut state.artwork,
        );
        let out_a = if from_has { 0.0 } else { dw.out_blur };
        let in_a = if to_has { 0.0 } else { dw.in_blur };
        (out_a + in_a).clamp(0.0, 1.0)
    } else {
        let has_art = state
            .artwork
            .get_or_load(
                track.album_art_uri.as_deref(),
                Some(track.uri.as_str()),
                track.file_path.as_deref(),
                ctx,
            )
            .is_some();

        paint_artwork_rect(
            ui,
            rect,
            radius,
            track.album_art_uri.as_deref(),
            Some(track.uri.as_str()),
            track.file_path.as_deref(),
            track.palette(),
            &mut state.artwork,
        );
        if has_art { 0.0 } else { 1.0 }
    };

    if fallback_emblem_alpha > 0.01 {
        let ea = alpha * fallback_emblem_alpha;
        let rot = if state.playback.is_playing {
            time_s * 0.24
        } else {
            0.0
        };
        let sz = rect.width().min(rect.height());
        paint_scallop(
            ui.painter(),
            rect.center(),
            sz * 0.34,
            sz * 0.295,
            12,
            rot,
            Color32::from_rgba_unmultiplied(255, 255, 255, (34.0 * ea) as u8),
        );
        paint_icon(
            ui.painter(),
            rect.center(),
            (sz * 0.26).clamp(16.0, 68.0),
            Icon::MusicNote,
            Color32::from_rgba_unmultiplied(255, 255, 255, (235.0 * ea) as u8),
        );
    }
}

fn current_live_lyric_line(state: &BusicState) -> Option<String> {
    let parsed = state.current_lyrics.as_ref()?;
    if parsed.is_pure_music || parsed.lines.is_empty() {
        return None;
    }
    let pos_ms = state.playback.position_ms + state.current_lyric_offset_ms();
    let idx = find_active_line_index(&parsed.lines, pos_ms);
    if idx >= 0 {
        let txt = parsed.lines[idx as usize].text.trim();
        if !txt.is_empty() {
            return Some(txt.to_string());
        }
    }
    None
}

fn paint_cover_bottom_deck(
    ui: &mut Ui,
    ctx: &egui::Context,
    deck_rect: Rect,
    track: &AudioTrack,
    automix: Option<(&AutoMixVisualTransition, f32)>,
    state: &mut BusicState,
    theme: &BusicTheme,
) {
    let avail_w = deck_rect.width().max(180.0);
    let sc = theme.stage_colors();
    let mut y = deck_rect.top();

    // ===== 1. Editorial Track Title + Inline Format Badge + Favorite Heart =====
    let header_h = 56.0;
    let fav_rect = Rect::from_center_size(
        pos2(deck_rect.right() - 22.0, y + header_h * 0.5),
        vec2(44.0, 44.0),
    );
    let text_max_w = (fav_rect.left() - deck_rect.left() - 10.0).max(120.0);

    let paint_meta_layer = |painter: &egui::Painter,
                            meta_track: &AudioTrack,
                            badge_raw: &str,
                            title_a: f32,
                            title_blur: f32,
                            sub_a: f32,
                            sub_blur: f32| {
        if title_a > 0.004 {
            let badge_str = (!badge_raw.is_empty()).then_some(badge_raw);
            let badge_w = badge_str
                .map(|b| {
                    painter
                        .layout_no_wrap(b.to_string(), font_bold(10.5), Color32::WHITE)
                        .size()
                        .x
                        + 14.0
                })
                .unwrap_or(0.0);
            let title_max_w =
                (text_max_w - if badge_w > 0.0 { badge_w + 8.0 } else { 0.0 }).max(80.0);
            let title_shown =
                truncate_to_width(painter, &meta_track.title, font_bold(24.0), title_max_w);
            let title_g =
                painter.layout_no_wrap(title_shown.clone(), font_bold(24.0), Color32::WHITE);
            paint_dissolving_text(
                painter,
                pos2(deck_rect.left(), y + 16.0),
                Align2::LEFT_CENTER,
                font_bold(24.0),
                &title_shown,
                sc.ink,
                0.48,
                0.88,
                title_a,
                title_blur,
            );
            if let Some(b) = badge_str {
                let bx = (deck_rect.left() + title_g.size().x + 8.0)
                    .min(deck_rect.left() + text_max_w - badge_w);
                let br = Rect::from_min_size(pos2(bx, y + 6.5), vec2(badge_w, 19.0));
                painter.rect_filled(
                    br,
                    CornerRadius::same(6),
                    sc.pill_bg_strong.gamma_multiply(title_a),
                );
                paint_dissolving_text(
                    painter,
                    br.center(),
                    Align2::CENTER_CENTER,
                    font_bold(10.5),
                    b,
                    sc.ink.gamma_multiply(0.86),
                    0.48,
                    0.88,
                    title_a,
                    title_blur * 0.65,
                );
            }
        }
        if sub_a > 0.004 {
            let sub_raw = if meta_track.album.trim().is_empty() {
                meta_track.artist.clone()
            } else {
                format!("{} · {}", meta_track.artist, meta_track.album)
            };
            let sub_shown = truncate_to_width(painter, &sub_raw, font_regular(14.0), text_max_w);
            paint_dissolving_text(
                painter,
                pos2(deck_rect.left(), y + 42.0),
                Align2::LEFT_CENTER,
                font_regular(14.0),
                &sub_shown,
                sc.ink.gamma_multiply(0.72),
                0.0,
                0.0,
                sub_a,
                sub_blur,
            );
        }
    };

    if let Some((vtr, el)) = automix {
        let dw = automix_dissolve_weights(el);
        let meta_clip = Rect::from_min_max(
            pos2(deck_rect.left() - 2.0, y - 4.0),
            pos2(deck_rect.left() + text_max_w + 2.0, y + header_h + 4.0),
        );
        let mp = ui
            .painter()
            .with_clip_rect(meta_clip.intersect(ui.clip_rect()));
        paint_meta_layer(
            &mp,
            &vtr.from_track,
            &vtr.from_format_badge,
            dw.out_title_alpha,
            dw.out_title_blur,
            dw.out_sub_alpha,
            dw.out_sub_blur,
        );
        paint_meta_layer(
            &mp,
            track,
            &state.playback.format_badge,
            dw.in_title_alpha,
            dw.in_title_blur,
            dw.in_sub_alpha,
            dw.in_sub_blur,
        );
    } else {
        paint_meta_layer(
            ui.painter(),
            track,
            &state.playback.format_badge,
            1.0,
            0.0,
            1.0,
            0.0,
        );
    }

    // Tactile Borderless Favorite Heart
    let is_fav = state.is_track_favorited(track);
    let fav_resp = ui.interact(fav_rect, Id::unique("np_cover_fav"), Sense::click());
    let fav_sc = animate_spring(
        ctx,
        Id::unique("m3e_np_fav_sc"),
        if fav_resp.is_pointer_button_down_on() {
            0.86
        } else {
            1.0
        },
        SpringSpec::FAST_SPATIAL,
    );
    ui.painter().circle_filled(
        fav_rect.center(),
        21.0 * fav_sc,
        if is_fav {
            Color32::from_rgba_unmultiplied(
                theme.heart.r(),
                theme.heart.g(),
                theme.heart.b(),
                if sc.dark { 52 } else { 36 },
            )
        } else {
            sc.pill_bg
        },
    );
    paint_icon(
        ui.painter(),
        fav_rect.center(),
        20.0 * fav_sc,
        if is_fav {
            Icon::HeartFilled
        } else {
            Icon::HeartOutline
        },
        if is_fav { theme.heart } else { sc.ink },
    );
    if fav_resp.clicked() {
        state.toggle_favorite(track);
    }

    y += header_h + 10.0;

    if let Some(tr_state) = &state.active_transition {
        let now = std::time::Instant::now();
        let remaining = tr_state.until.saturating_duration_since(now);
        let progress = tr_state.progress(now);
        if state.playback.is_playing && !remaining.is_zero() {
            ctx.request_repaint_after(remaining.min(std::time::Duration::from_millis(80)));
        }
        let info = &tr_state.info;
        let tr = Rect::from_min_size(pos2(deck_rect.left(), y), vec2(avail_w, 28.0));
        ui.painter()
            .rect_filled(tr, CornerRadius::same(14), sc.pill_bg);
        if progress > 0.01 {
            let fill_w = (tr.width() * progress).clamp(16.0_f32.min(tr.width()), tr.width());
            let fill_rect = Rect::from_min_size(tr.min, vec2(fill_w, tr.height()));
            ui.painter().rect_filled(
                fill_rect,
                CornerRadius::same(14),
                sc.accent.gamma_multiply(if sc.dark { 0.28 } else { 0.18 }),
            );
        }
        paint_icon(
            ui.painter(),
            pos2(tr.left() + 14.0, tr.center().y),
            14.0,
            Icon::MusicNote,
            sc.accent,
        );
        let mut label = String::from(match info.style {
            busic_audio::TransitionStyle::StemVocal => state.t("AutoMix 人声避让", "AutoMix Vocal"),
            busic_audio::TransitionStyle::BeatMatch => state.t("AutoMix 节拍对齐", "AutoMix Beat"),
            busic_audio::TransitionStyle::PhraseFade => state.t("AutoMix 平滑过渡", "AutoMix Fade"),
            busic_audio::TransitionStyle::Gapless => state.t("无缝衔接", "Gapless"),
        });
        if info.beat_matched {
            if let Some(bpm) = info.from_bpm.or(info.to_bpm) {
                label.push_str(&format!(" · {:.0} BPM", bpm.round()));
            }
        }
        if let (Some(k1), Some(k2)) = (&info.from_key, &info.to_key) {
            if k1 == k2 {
                label.push_str(&format!(" · {k1}"));
            } else {
                label.push_str(&format!(" · {k1}→{k2}"));
            }
        }
        if !info.next_title.is_empty() {
            label.push_str(&format!(" · {}", info.next_title));
        }
        let clipped = truncate_to_width(
            ui.painter(),
            &label,
            font_medium(12.0),
            (avail_w - 38.0).max(60.0),
        );
        paint_medium_text(
            ui.painter(),
            pos2(tr.left() + 27.0, tr.center().y),
            Align2::LEFT_CENTER,
            &clipped,
            12.0,
            sc.ink,
        );
        y += 36.0;
    }

    // ===== 2. Quiet Single-Line Live Lyric Whisper (only when lyrics exist; zero empty clutter!) =====
    if state.settings.lyrics_settings.show_cover_preview_lyric
        && let Some(line_txt) = current_live_lyric_line(state)
    {
        let lr = Rect::from_min_size(pos2(deck_rect.left(), y), vec2(avail_w, 24.0));
        let lresp = ui.interact(lr, Id::unique("np_lyric_whisper"), Sense::click());
        ui.painter()
            .circle_filled(pos2(lr.left() + 4.0, lr.center().y), 3.0, sc.accent);
        let l_clip = truncate_to_width(
            ui.painter(),
            &line_txt,
            font_medium(13.2),
            (avail_w - 18.0).max(60.0),
        );
        paint_medium_text(
            ui.painter(),
            pos2(lr.left() + 14.0, lr.center().y),
            Align2::LEFT_CENTER,
            &l_clip,
            13.2,
            sc.accent.gamma_multiply(0.95),
        );
        if lresp.clicked() {
            state.now_playing_page = NowPlayingPage::Lyrics;
            state.show_now_playing_menu = false;
            ctx.request_repaint();
        }
        y += 30.0;
    }

    // ===== 3. Full-Width Per-Song Acoustic Waveform Scrubber =====
    let dur_ms = state.playback.duration_ms.max(track.duration_ms).max(1);
    let bar_rect = Rect::from_min_size(pos2(deck_rect.left(), y + 4.0), vec2(avail_w, 34.0));
    ctx.data_mut(|d| d.insert_temp(np_waveform_rect_id(), bar_rect));
    let bar_resp = ui.interact(
        bar_rect,
        Id::unique("np_waveform_seek"),
        Sense::click_and_drag(),
    );
    if bar_resp.dragged() || bar_resp.clicked() {
        if let Some(p) = bar_resp.interact_pointer_pos() {
            let f = ((p.x - bar_rect.left()) / bar_rect.width().max(1.0)).clamp(0.0, 1.0);
            let target = (f * dur_ms as f32).round() as i64;
            if bar_resp.clicked() {
                state.seek_drag_ms = None;
                state.engine.seek_to(target);
            } else {
                state.seek_drag_ms = Some(target);
            }
        }
    }
    if bar_resp.drag_stopped() {
        if let Some(target) = state.seek_drag_ms.take() {
            state.engine.seek_to(target);
        }
    }

    let display_pos = state
        .seek_drag_ms
        .unwrap_or(state.playback.position_ms)
        .max(0);
    let frac = (display_pos as f32 / dur_ms as f32).clamp(0.0, 1.0);

    let wave_phase = advance_phase(
        ctx,
        Id::unique("m3e_np_wave_phase"),
        if state.playback.is_playing { 4.2 } else { 0.0 },
    );
    let play_energy = animate_spring(
        ctx,
        Id::unique("m3e_np_play_energy"),
        if state.playback.is_playing { 1.0 } else { 0.0 },
        SpringSpec::EFFECTS,
    )
    .clamp(0.0, 1.0);
    let scrub_exp = animate_spring(
        ctx,
        Id::unique("m3e_np_scrub_exp"),
        if state.seek_drag_ms.is_some() || bar_resp.is_pointer_button_down_on() {
            1.0
        } else {
            0.0
        },
        SpringSpec::FAST_SPATIAL,
    )
    .clamp(0.0, 1.0);

    let (wave_seed, wave_frac, wave_v_scale) = if state.seek_drag_ms.is_none()
        && scrub_exp <= 0.05
        && let Some((vtr, el)) = automix
    {
        let wm = automix_waveform_morph_state(el);
        if wm.use_incoming {
            (track_waveform_seed(&track.id), frac, wm.vertical_scale)
        } else {
            (
                track_waveform_seed(&vtr.from_track.id),
                vtr.from_progress,
                wm.vertical_scale,
            )
        }
    } else {
        (track_waveform_seed(&track.id), frac, 1.0)
    };
    let visual_wave = Rect::from_center_size(bar_rect.center(), vec2(avail_w, 26.0));
    paint_acoustic_waveform_progress_scaled(
        ui.painter(),
        visual_wave,
        wave_seed,
        wave_frac,
        play_energy,
        wave_phase,
        sc.accent,
        sc.wave_unplayed,
        sc.ink,
        scrub_exp,
        wave_v_scale,
    );

    // Floating MD3E scrub time bubble right above thumb while dragging
    if let Some(scrub_ms) = state.seek_drag_ms {
        let tx = (bar_rect.left() + frac * avail_w)
            .clamp(bar_rect.left() + 28.0, bar_rect.right() - 28.0);
        let tip_rect = Rect::from_center_size(pos2(tx, bar_rect.top() - 14.0), vec2(56.0, 24.0));
        ui.painter()
            .rect_filled(tip_rect, CornerRadius::same(12), sc.accent);
        paint_bold_text(
            ui.painter(),
            tip_rect.center(),
            Align2::CENTER_CENTER,
            &format_duration_ms(scrub_ms),
            11.5,
            sc.on_accent,
        );
    }

    // Monospace timestamps cleanly tucked underneath
    let ts_y = bar_rect.bottom() + 9.0;
    ui.painter().text(
        pos2(deck_rect.left(), ts_y),
        Align2::LEFT_CENTER,
        format_duration_ms(display_pos),
        egui::FontId::monospace(11.8),
        sc.ink.gamma_multiply(0.72),
    );
    ui.painter().text(
        pos2(deck_rect.right(), ts_y),
        Align2::RIGHT_CENTER,
        format_duration_ms(dur_ms),
        egui::FontId::monospace(11.8),
        sc.ink.gamma_multiply(0.72),
    );

    // ===== 4. Connected Asymmetric MD3E Transport Row (ZERO bottom 4-button clutter!) =====
    let tr_cy = (deck_rect.bottom() - 36.0).max(ts_y + 46.0);
    let cx = deck_rect.center().x;
    // Guaranteed clean breathing gaps across all phone screen widths
    let fab_w = 80.0;
    let fab_h = 64.0;
    let skip_w = 52.0;
    let skip_h = 48.0;
    let inner_gap = ((avail_w - fab_w - skip_w * 2.0 - 84.0) * 0.22).clamp(11.0, 20.0);
    let skip_offset = fab_w * 0.5 + inner_gap + skip_w * 0.5;

    // Slot 0: Play Mode (anchored cleanly near left edge)
    let m_rect = Rect::from_center_size(pos2(deck_rect.left() + 20.0, tr_cy), vec2(42.0, 42.0));
    let m_resp = ui.interact(m_rect, Id::unique("np_play_mode"), Sense::click());
    let mode_special = state.playback.play_mode != PlayMode::Order;
    if mode_special {
        ui.painter()
            .circle_filled(m_rect.center(), 20.0, sc.pill_bg);
    }
    let mode_icon = match state.playback.play_mode {
        PlayMode::Order => Icon::RepeatAll,
        PlayMode::Shuffle => Icon::Shuffle,
        PlayMode::Single => Icon::RepeatOne,
    };
    paint_icon(
        ui.painter(),
        m_rect.center(),
        20.0,
        mode_icon,
        if mode_special {
            sc.accent
        } else {
            sc.ink.gamma_multiply(0.78)
        },
    );
    if m_resp.clicked() {
        let next = state.playback.play_mode.next();
        state.engine.set_play_mode(next);
        state.mark_dirty();
    }

    // Slot 1: Prev Tonal Squircle
    let p_rect = Rect::from_center_size(pos2(cx - skip_offset, tr_cy), vec2(skip_w, skip_h));
    let p_resp = ui.interact(p_rect, Id::unique("np_prev_btn"), Sense::click());
    let ps = animate_spring(
        ctx,
        Id::unique("m3e_np_prev_sc"),
        if p_resp.is_pointer_button_down_on() {
            0.90
        } else {
            1.0
        },
        SpringSpec::FAST_SPATIAL,
    );
    let prev_draw = Rect::from_center_size(p_rect.center(), vec2(skip_w * ps, skip_h * ps));
    ui.painter()
        .rect_filled(prev_draw, CornerRadius::same(22), sc.pill_bg_strong);
    paint_icon(ui.painter(), p_rect.center(), 21.0 * ps, Icon::Prev, sc.ink);
    if p_resp.clicked() {
        state.engine.skip_previous();
    }

    // Slot 2: Wide Center Expressive Morphing Play/Pause FAB (80 x 64dp)
    let fab_rect = Rect::from_center_size(pos2(cx, tr_cy), vec2(fab_w, fab_h));
    let fab_resp = ui.interact(fab_rect, Id::unique("np_play_fab_wide"), Sense::click());
    let fab_morph = animate_spring(
        ctx,
        Id::unique("m3e_np_fab_morph"),
        if state.playback.is_playing { 1.0 } else { 0.0 },
        SpringSpec::DEFAULT_SPATIAL,
    )
    .clamp(0.0, 1.0);
    let fab_sc = animate_spring(
        ctx,
        Id::unique("m3e_np_fab_sc"),
        if fab_resp.is_pointer_button_down_on() {
            0.90
        } else {
            1.0
        },
        SpringSpec::FAST_SPATIAL,
    );
    let fab_draw = Rect::from_center_size(fab_rect.center(), fab_rect.size() * fab_sc);
    let fab_r = egui::lerp(32.0f32..=21.0f32, fab_morph).round() as u8;
    paint_elevation_shadow(
        ui.painter(),
        fab_draw,
        fab_r as f32,
        0.9,
        Color32::BLACK,
        sc.dark,
    );
    ui.painter()
        .rect_filled(fab_draw, CornerRadius::same(fab_r), sc.accent);
    paint_icon(
        ui.painter(),
        fab_draw.center(),
        24.0 * fab_sc,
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

    // Slot 3: Next Tonal Squircle
    let n_rect = Rect::from_center_size(pos2(cx + skip_offset, tr_cy), vec2(skip_w, skip_h));
    let n_resp = ui.interact(n_rect, Id::unique("np_next_btn"), Sense::click());
    let ns = animate_spring(
        ctx,
        Id::unique("m3e_np_next_sc"),
        if n_resp.is_pointer_button_down_on() {
            0.90
        } else {
            1.0
        },
        SpringSpec::FAST_SPATIAL,
    );
    let next_draw = Rect::from_center_size(n_rect.center(), vec2(skip_w * ns, skip_h * ns));
    ui.painter()
        .rect_filled(next_draw, CornerRadius::same(22), sc.pill_bg_strong);
    paint_icon(ui.painter(), n_rect.center(), 21.0 * ns, Icon::Next, sc.ink);
    if n_resp.clicked() {
        state.engine.skip_next();
    }

    // Slot 4: Queue (anchored cleanly near right edge)
    let q_rect = Rect::from_center_size(pos2(deck_rect.right() - 20.0, tr_cy), vec2(42.0, 42.0));
    let q_resp = ui.interact(q_rect, Id::unique("np_queue_btn"), Sense::click());
    paint_icon(
        ui.painter(),
        q_rect.center(),
        20.0,
        Icon::Queue,
        sc.ink.gamma_multiply(0.82),
    );
    if q_resp.clicked() {
        state.show_queue_sheet = true;
    }
}

/// Anchored top-right MD3E More Popover Menu housing the 4 folded utility actions:
/// Breeze Stems, Lyrics/Cover switch, Sleep Timer, and Add to Playlist.
fn paint_now_playing_more_menu(
    ctx: &egui::Context,
    screen: Rect,
    anchor_top_right: egui::Pos2,
    track: &AudioTrack,
    state: &mut BusicState,
    theme: &BusicTheme,
) {
    let menu_t = animate_spring(
        ctx,
        Id::unique("m3e_np_more_menu_t"),
        if state.show_now_playing_menu {
            1.0
        } else {
            0.0
        },
        SpringSpec::FAST_SPATIAL,
    )
    .clamp(0.0, 1.0);

    if menu_t <= 0.02 {
        return;
    }

    let sc = theme.stage_colors();
    // Tap-outside dismiss scrim
    egui::Area::new(Id::unique("busic_np_menu_backdrop"))
        .order(Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let resp = ui.allocate_rect(screen, Sense::click());
            ui.painter().rect_filled(
                screen,
                0.0,
                Color32::from_rgba_unmultiplied(
                    0,
                    0,
                    0,
                    ((if sc.dark { 68.0 } else { 34.0 }) * menu_t) as u8,
                ),
            );
            if resp.clicked() {
                state.show_now_playing_menu = false;
            }
        });

    let menu_w = 228.0;
    let row_h = 52.0;
    let pad_y = 8.0;
    let menu_h = row_h * 4.0 + pad_y * 2.0;
    let scale = egui::lerp(0.86f32..=1.0f32, menu_t);
    let draw_w = menu_w * scale;
    let draw_h = menu_h * scale;
    let menu_rect = Rect::from_min_size(
        pos2(anchor_top_right.x - draw_w, anchor_top_right.y),
        vec2(draw_w, draw_h),
    );

    egui::Area::new(Id::unique("busic_np_more_menu"))
        .order(Order::Tooltip)
        .fixed_pos(menu_rect.min)
        .show(ctx, |ui| {
            ui.set_min_size(menu_rect.size());
            ui.set_max_size(menu_rect.size());
            ui.multiply_opacity(menu_t);

            paint_elevation_shadow(
                ui.painter(),
                menu_rect,
                24.0,
                1.35 * menu_t,
                Color32::BLACK,
                sc.dark,
            );

            // Adaptive light/dark elevated borderless MD3E popover container
            let menu_bg = Color32::from_rgba_unmultiplied(
                sc.popover_bg.r(),
                sc.popover_bg.g(),
                sc.popover_bg.b(),
                (246.0 * menu_t) as u8,
            );
            ui.painter()
                .rect_filled(menu_rect, CornerRadius::same(24), menu_bg);

            let stem_active = state.stem_config.enabled;
            let stem_status = if stem_active {
                state.stem_config.badge_label().to_string()
            } else {
                state.t("原声", "Original").to_string()
            };

            let timer_active = state.sleep_timer.active_option != SleepTimerOption::Off;
            let timer_status = if !timer_active {
                state.t("关闭", "Off").to_string()
            } else if state.sleep_timer.stop_after_current_track {
                state.t("播完本曲", "After").to_string()
            } else {
                format_duration_ms((state.sleep_timer.remaining_seconds as i64) * 1000)
            };

            let is_lyrics = state.now_playing_page == NowPlayingPage::Lyrics;
            let items: [(Icon, &str, Option<(&str, bool)>, Color32, Color32); 4] = [
                (
                    Icon::Sliders,
                    state.t("Breeze 分轨", "Breeze Stems"),
                    Some((stem_status.as_str(), stem_active)),
                    if stem_active {
                        theme.tertiary_container
                    } else {
                        sc.popover_icon_bg
                    },
                    if stem_active {
                        theme.on_tertiary_container
                    } else {
                        sc.ink
                    },
                ),
                (
                    if is_lyrics { Icon::Disc } else { Icon::Lyrics },
                    if is_lyrics {
                        state.t("封面视图", "Cover Stage")
                    } else {
                        state.t("歌词舞台", "Lyrics Stage")
                    },
                    None,
                    sc.popover_icon_bg,
                    sc.ink,
                ),
                (
                    Icon::Clock,
                    state.t("定时关闭", "Sleep Timer"),
                    Some((timer_status.as_str(), timer_active)),
                    if timer_active {
                        theme.primary_container
                    } else {
                        sc.popover_icon_bg
                    },
                    if timer_active {
                        theme.on_primary_container
                    } else {
                        sc.ink
                    },
                ),
                (
                    Icon::Plus,
                    state.t("添加到歌单", "Add to Playlist"),
                    None,
                    sc.popover_icon_bg,
                    sc.ink,
                ),
            ];

            let mut clicked_idx: Option<usize> = None;
            let inner_pad_x = 8.0 * scale;
            let eff_row_h = row_h * scale;
            for (idx, (icon, label, badge, ic_bg, ic_fg)) in items.into_iter().enumerate() {
                let r = Rect::from_min_size(
                    pos2(
                        menu_rect.left() + inner_pad_x,
                        menu_rect.top() + pad_y * scale + idx as f32 * eff_row_h,
                    ),
                    vec2((draw_w - inner_pad_x * 2.0).max(40.0), eff_row_h),
                );
                let resp = ui.interact(
                    r,
                    Id::unique(("np_more_row", idx)),
                    if menu_t > 0.6 {
                        Sense::click()
                    } else {
                        Sense::hover()
                    },
                );
                if resp.is_pointer_button_down_on() || resp.hovered() {
                    ui.painter().rect_filled(
                        r.shrink2(vec2(0.0, 2.0)),
                        CornerRadius::same(16),
                        sc.pill_hover,
                    );
                }

                let ic_center = pos2(r.left() + 21.0 * scale, r.center().y);
                ui.painter().circle_filled(ic_center, 16.0 * scale, ic_bg);
                paint_icon(ui.painter(), ic_center, 15.5 * scale, icon, ic_fg);

                paint_medium_text(
                    ui.painter(),
                    pos2(r.left() + 46.0 * scale, r.center().y),
                    Align2::LEFT_CENTER,
                    label,
                    14.0,
                    sc.ink,
                );

                if let Some((btxt, b_active)) = badge {
                    let fg = if b_active {
                        theme.on_tertiary_container
                    } else {
                        sc.ink.gamma_multiply(0.62)
                    };
                    let g = ui
                        .painter()
                        .layout_no_wrap(btxt.to_string(), font_medium(11.2), fg);
                    let bw = (g.size().x + 14.0).max(38.0);
                    let br = Rect::from_center_size(
                        pos2(r.right() - bw * 0.5 - 6.0, r.center().y),
                        vec2(bw, 22.0 * scale),
                    );
                    if b_active {
                        ui.painter().rect_filled(
                            br,
                            CornerRadius::same(11),
                            theme.tertiary_container,
                        );
                    }
                    paint_medium_text(
                        ui.painter(),
                        br.center(),
                        Align2::CENTER_CENTER,
                        btxt,
                        11.2,
                        fg,
                    );
                }

                if resp.clicked() {
                    clicked_idx = Some(idx);
                }
            }

            if let Some(idx) = clicked_idx {
                state.show_now_playing_menu = false;
                match idx {
                    0 => state.show_stem_mixer_sheet = true,
                    1 => {
                        state.now_playing_page = if state.now_playing_page == NowPlayingPage::Cover
                        {
                            NowPlayingPage::Lyrics
                        } else {
                            state.clear_lyrics_selection();
                            NowPlayingPage::Cover
                        };
                        ctx.request_repaint();
                    }
                    2 => state.show_sleep_timer_sheet = true,
                    3 => state.add_to_playlist_target = Some(track.clone()),
                    _ => {}
                }
            }
        });
}

#[allow(clippy::too_many_arguments)]
fn paint_blurred_cover_backdrop(
    painter: &egui::Painter,
    rect: Rect,
    screen: Rect,
    corner_radius: f32,
    alpha: f32,
    dark: bool,
    fluid_palette: &FluidBackgroundPalette,
    phase: f32,
    blur_from: Option<&(TextureHandle, f32)>,
    blur_target: Option<&(TextureHandle, f32)>,
    blur_mix: f32,
) {
    let a = alpha.clamp(0.0, 1.0);
    if a <= 0.005 || rect.width() <= 1.0 || rect.height() <= 1.0 {
        return;
    }

    if blur_from.is_none() && blur_target.is_none() {
        paint_fluid_mesh_rounded(painter, rect, corner_radius, a, fluid_palette, phase);
        return;
    }

    let r_u8 = corner_radius.round().clamp(0.0, 255.0) as u8;
    let cr = CornerRadius::same(r_u8);
    let mix = blur_mix.clamp(0.0, 1.0);

    // Base backing beneath the blurred cover (or smooth fluid fallback while fading in/out of artless tracks)
    if (blur_from.is_none() && mix < 0.995) || blur_target.is_none() {
        paint_fluid_mesh_rounded(painter, rect, corner_radius, a, fluid_palette, phase);
    } else {
        painter.rect_filled(rect, cr, fluid_palette.base.gamma_multiply(a));
    }

    let paint_tex = |tex: &TextureHandle, opacity: f32| {
        let op = opacity.clamp(0.0, 1.0);
        if op <= 0.005 {
            return;
        }
        let uv = compute_enlarged_cover_uv(tex, rect, screen, phase);
        let tint = if op >= 0.995 {
            Color32::WHITE
        } else {
            Color32::from_rgba_unmultiplied(255, 255, 255, (op * 255.0).round() as u8)
        };
        painter.add(Shape::Rect(
            egui::epaint::RectShape::filled(rect, cr, tint).with_texture(tex.id(), uv),
        ));
    };

    if let Some((from_tex, _)) = blur_from {
        if mix < 0.995 {
            let from_op = if blur_target.is_some() {
                a
            } else {
                a * (1.0 - mix)
            };
            paint_tex(from_tex, from_op);
        }
    }
    if let Some((target_tex, _)) = blur_target {
        paint_tex(target_tex, a * mix);
    }

    // Adaptive Light/Dark atmospheric readability veil scaled to actual cover luminance
    let fallback_luma = if dark { 0.30 } else { 0.72 };
    let from_luma = blur_from.map(|(_, l)| *l).unwrap_or(fallback_luma);
    let target_luma = blur_target.map(|(_, l)| *l).unwrap_or(fallback_luma);
    let cover_luma = egui::lerp(from_luma..=target_luma, mix).clamp(0.0, 1.0);

    let (veil_rgb, veil_a) = if dark {
        (
            lerp_color(Color32::from_rgb(8, 10, 16), fluid_palette.base, 0.32),
            egui::lerp(0.32f32..=0.58f32, cover_luma),
        )
    } else {
        (
            lerp_color(Color32::from_rgb(248, 250, 255), fluid_palette.base, 0.26),
            egui::lerp(0.62f32..=0.34f32, cover_luma),
        )
    };
    let veil_u8 = (veil_a * a * 255.0).round().clamp(0.0, 255.0) as u8;
    if veil_u8 > 0 {
        painter.rect_filled(
            rect,
            cr,
            Color32::from_rgba_unmultiplied(veil_rgb.r(), veil_rgb.g(), veil_rgb.b(), veil_u8),
        );
    }

    if corner_radius <= 0.5 {
        paint_vertical_edge_scrim(painter, rect, dark, veil_rgb, a);
    }
}

fn compute_enlarged_cover_uv(tex: &TextureHandle, rect: Rect, screen: Rect, phase: f32) -> Rect {
    const COVER_ZOOM: f32 = 1.52;
    let [tw, th] = tex.resolution();
    let tex_aspect = (tw.max(1) as f32) / (th.max(1) as f32);
    let screen_w = screen.width().max(1.0);
    let screen_h = screen.height().max(1.0);
    let screen_aspect = screen_w / screen_h;

    let (base_w, base_h) = if (tex_aspect - screen_aspect).abs() < 0.005 {
        (1.0, 1.0)
    } else if tex_aspect > screen_aspect {
        ((screen_aspect / tex_aspect).clamp(0.05, 1.0), 1.0)
    } else {
        (1.0, (tex_aspect / screen_aspect).clamp(0.05, 1.0))
    };

    let zw = (base_w / COVER_ZOOM).clamp(0.05, 1.0);
    let zh = (base_h / COVER_ZOOM).clamp(0.05, 1.0);
    let max_dx = ((1.0 - zw) * 0.5).min(0.024).max(0.0);
    let max_dy = ((1.0 - zh) * 0.5).min(0.024).max(0.0);
    let cx = 0.5 + (phase * 0.37).sin() * max_dx;
    let cy = 0.5 + (phase * 0.29 + 1.1).cos() * max_dy;
    let screen_uv = Rect::from_center_size(pos2(cx, cy), vec2(zw, zh));

    let fx0 = ((rect.left() - screen.left()) / screen_w).clamp(0.0, 1.0);
    let fx1 = ((rect.right() - screen.left()) / screen_w).clamp(0.0, 1.0);
    let fy0 = ((rect.top() - screen.top()) / screen_h).clamp(0.0, 1.0);
    let fy1 = ((rect.bottom() - screen.top()) / screen_h).clamp(0.0, 1.0);

    Rect::from_min_max(
        pos2(
            egui::lerp(screen_uv.left()..=screen_uv.right(), fx0),
            egui::lerp(screen_uv.top()..=screen_uv.bottom(), fy0),
        ),
        pos2(
            egui::lerp(screen_uv.left()..=screen_uv.right(), fx1),
            egui::lerp(screen_uv.top()..=screen_uv.bottom(), fy1),
        ),
    )
}

fn paint_vertical_edge_scrim(
    painter: &egui::Painter,
    rect: Rect,
    dark: bool,
    tint_rgb: Color32,
    alpha: f32,
) {
    let top_a = (if dark { 0.16 } else { 0.14 } * alpha * 255.0).round() as u8;
    let bot_a = (if dark { 0.24 } else { 0.18 } * alpha * 255.0).round() as u8;
    let c_top = Color32::from_rgba_unmultiplied(tint_rgb.r(), tint_rgb.g(), tint_rgb.b(), top_a);
    let c_mid = Color32::from_rgba_unmultiplied(tint_rgb.r(), tint_rgb.g(), tint_rgb.b(), 0);
    let c_bot = Color32::from_rgba_unmultiplied(tint_rgb.r(), tint_rgb.g(), tint_rgb.b(), bot_a);

    let y0 = rect.top();
    let y1 = rect.top() + rect.height() * 0.22;
    let y2 = rect.top() + rect.height() * 0.72;
    let y3 = rect.bottom();
    let stops = [(y0, c_top), (y1, c_mid), (y2, c_mid), (y3, c_bot)];

    let mut mesh = Mesh::default();
    for (y, col) in stops {
        mesh.colored_vertex(pos2(rect.left(), y), col);
        mesh.colored_vertex(pos2(rect.right(), y), col);
    }
    for row in 0..3u32 {
        let a = row * 2;
        let b = a + 1;
        let c = a + 2;
        let d = a + 3;
        mesh.add_triangle(a, b, d);
        mesh.add_triangle(a, d, c);
    }
    painter.add(Shape::mesh(mesh));
}
