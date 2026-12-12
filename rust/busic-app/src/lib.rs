//! Busic pure-Rust Android & Desktop native GUI application (Material 3 Expressive).

pub mod artwork;
pub mod platform;
pub mod state;
pub mod ui;

use std::time::Instant;

use egui::emath::TSTransform;
use egui::{
    Align2, CentralPanel, Color32, CornerRadius, Frame, Id, Margin, Rect, Sense, Ui, UiBuilder,
    pos2, vec2,
};

use crate::platform::SharedPlatform;
use crate::state::{BusicState, CardRevealFade, Route, SharedBadgeShape, SharedElementOrigin};
use crate::ui::components::{
    ImeFrameEvents, ImeSyncCommand, floating_bottom_dock, ime_cmd_id, ime_events_id, lerp_color,
    paint_artwork_rect_parallax, paint_bold_text, paint_toast,
};
use crate::ui::home::show_root_screen;
use crate::ui::icons::paint_icon;
use crate::ui::lyrics_stage::{show_lyrics_search_sheet, show_lyrics_settings_sheet};
use crate::ui::motion::{
    lerp_rect, m3_emphasized_decelerate, m3_emphasized_standard, peek_phase, smoothstep,
};
use crate::ui::now_playing::{show_now_playing_overlay, step_now_playing_open_progress};
use crate::ui::onboarding::{show_onboarding, show_splash};
use crate::ui::online_screens::{
    show_netease_album_detail, show_netease_daily, show_netease_hub, show_netease_login_dialog,
    show_netease_playlist_detail, show_qq_account_dialog, show_qq_library, show_qq_playlist_picker,
};
use crate::ui::shapes::{paint_elevation_shadow, paint_scallop};
use crate::ui::stem_mixer::show_stem_mixer_sheet;
use crate::ui::sub_screens::{
    show_about, show_add_online_source_dialog, show_add_to_playlist_sheet, show_album_detail,
    show_create_playlist_dialog, show_favorites, show_folder_detail, show_local_folders,
    show_local_music, show_online_sources, show_open_source_licenses, show_queue_sheet,
    show_recent, show_search, show_settings, show_sleep_timer_sheet, show_track_action_sheet,
    show_user_playlist_detail,
};
use crate::ui::theme::{BusicTheme, install_system_cjk_fonts};

pub struct BusicApp {
    state: BusicState,
    current_theme: BusicTheme,
    last_target_theme: BusicTheme,
    last_dark_mode: Option<bool>,
    last_now_playing: bool,
    last_frame_time: f64,
    rendered_frames: u32,
    first_frame_notified: bool,
}

impl BusicApp {
    pub fn new(cc: &eframe::CreationContext<'_>, platform: SharedPlatform) -> Self {
        crate::platform::register_repaint_context(cc.egui_ctx.clone());
        install_system_cjk_fonts(&cc.egui_ctx);
        let state = BusicState::new(platform);
        let theme = state.initial_md3_theme();
        theme.apply_to_egui(&cc.egui_ctx);
        Self {
            state,
            current_theme: theme,
            last_target_theme: theme,
            last_dark_mode: None,
            last_now_playing: false,
            last_frame_time: 0.0,
            rendered_frames: 0,
            first_frame_notified: false,
        }
    }
}

impl eframe::App for BusicApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        self.current_theme.surface.to_normalized_gamma_f32()
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let was_stopped = self.state.app_was_stopped;
        self.state.tick(&ctx);
        if was_stopped && !self.state.app_was_stopped {
            self.first_frame_notified = false;
            self.rendered_frames = 0;
        }

        let now_s = ctx.input(|i| i.time);
        let dt = ((now_s - self.last_frame_time) as f32).clamp(0.0, 0.05);
        self.last_frame_time = now_s;

        // Resolve live pure Material Design 3 theme (Android wallpaper Monet by default)
        let target_theme = self.state.resolve_md3_theme(&ctx);
        let dark_changed = self.last_dark_mode != Some(self.state.dark_mode);
        let target_changed = self.last_target_theme != target_theme;
        let mut theme_stepped = false;

        if dark_changed {
            self.current_theme = target_theme;
            theme_stepped = true;
        } else if self.current_theme != target_theme {
            let blend = (dt * 8.0).clamp(0.08, 1.0);
            self.current_theme = self.current_theme.lerp(&target_theme, blend);
            theme_stepped = true;
            ctx.request_repaint();
        }

        // Advance Now Playing seamless expand/collapse spring & live 1:1 drag-to-dismiss state
        // once per frame so background depth, dock cradle, and sheet stay synchronized.
        let np_open_t = step_now_playing_open_progress(&ctx, &mut self.state);
        let np_active = np_open_t >= 0.52;

        if dark_changed || target_changed || theme_stepped || self.last_now_playing != np_active {
            self.current_theme.apply_to_egui(&ctx);
            // Both Home and Now Playing fluid backgrounds follow Light/Dark polarity natively
            self.state
                .platform
                .set_light_status_bar(!self.state.dark_mode);
            self.last_dark_mode = Some(self.state.dark_mode);
            self.last_target_theme = target_theme;
            self.last_now_playing = np_active;
        }
        let theme = self.current_theme;

        // Handle Escape key as Back on desktop/hardware keyboard
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.state.go_back();
        }

        CentralPanel::default()
            .frame(Frame::new().fill(theme.surface).inner_margin(Margin::ZERO))
            .show(ui, |ui| {
                // 1. Splash screen
                if Instant::now() < self.state.splash_until {
                    show_splash(ui, &theme);
                    return;
                }

                // 2. Onboarding wizard on first launch
                if !self.state.has_completed_onboarding {
                    show_onboarding(ui, &mut self.state, &theme);
                    return;
                }

                // 3. Main screen router with subtle depth recession beneath expanding Now Playing
                if np_open_t > 0.004 && np_open_t < 0.994 {
                    let full = ui.max_rect();
                    let s = egui::lerp(1.0f32..=0.952f32, smoothstep(0.0, 0.92, np_open_t));
                    let c = full.center().to_vec2();
                    let bg_tf = TSTransform::new(c * (1.0 - s), s);
                    let mut host =
                        ui.new_child(UiBuilder::new().id_salt("np_bg_host").max_rect(full));
                    host.with_visual_transform(bg_tf, |ui| {
                        ui.set_clip_rect(bg_tf.inverse() * full);
                        render_route_with_transitions(ui, &mut self.state, &theme, now_s);
                    });
                } else if np_open_t < 0.994 {
                    render_route_with_transitions(ui, &mut self.state, &theme, now_s);
                }
            });

        // 4. MD3E Unified Sculpted Bottom Dock (synchronizes handoff with Now Playing morph)
        let on_search = matches!(self.state.current_route(), Route::Search);
        let hide_dock = on_search || self.state.ime_visible;
        if Instant::now() >= self.state.splash_until && self.state.has_completed_onboarding {
            floating_bottom_dock(&ctx, &mut self.state, &theme, hide_dock, np_open_t);
            if self.state.show_now_playing && np_open_t <= 0.004 {
                ctx.request_repaint();
            }
        }

        // 5. Full-screen Now Playing overlay with seamless Mini-Player Container Transform
        if self.state.playback.current_track.is_some()
            && (self.state.show_now_playing || np_open_t > 0.004)
        {
            show_now_playing_overlay(&ctx, &mut self.state, &theme, np_open_t);
        }

        // 6. MD3E Modal bottom sheets & dialogs
        if self.state.show_queue_sheet {
            show_queue_sheet(&ctx, &mut self.state, &theme);
        }
        if self.state.show_sleep_timer_sheet {
            show_sleep_timer_sheet(&ctx, &mut self.state, &theme);
        }
        if self.state.show_stem_mixer_sheet {
            show_stem_mixer_sheet(&ctx, &mut self.state, &theme);
        }
        if self.state.show_lyrics_settings_sheet {
            show_lyrics_settings_sheet(&ctx, &mut self.state, &theme);
        }
        if self.state.show_lyrics_search_sheet {
            show_lyrics_search_sheet(&ctx, &mut self.state, &theme);
        }
        if self.state.track_action_target.is_some() {
            show_track_action_sheet(&ctx, &mut self.state, &theme);
        }
        if self.state.add_to_playlist_target.is_some() {
            show_add_to_playlist_sheet(&ctx, &mut self.state, &theme);
        }
        if self.state.show_create_playlist_dialog {
            show_create_playlist_dialog(&ctx, &mut self.state, &theme);
        }
        if self.state.show_add_online_source_dialog {
            show_add_online_source_dialog(&ctx, &mut self.state, &theme);
        }
        if self.state.show_netease_login_dialog {
            show_netease_login_dialog(&ctx, &mut self.state, &theme);
        }
        if self.state.show_qq_account_dialog {
            show_qq_account_dialog(&ctx, &mut self.state, &theme);
        }
        if self.state.qq_playlist_picker_track.is_some() {
            show_qq_playlist_picker(&ctx, &mut self.state, &theme);
        }

        // 7. MD3E Inverse Snackbar / Toast
        if let Some((msg, _)) = &self.state.toast {
            paint_toast(&ctx, msg, self.state.insets.top, &theme);
        }

        // 8. Flush outbound Android IME commands & clear any unconsumed IME events
        let ime_cmd = ctx.data_mut(|d| {
            let cmd = d.get_temp::<ImeSyncCommand>(ime_cmd_id());
            d.remove_temp::<ImeSyncCommand>(ime_cmd_id());
            d.insert_temp(ime_events_id(), ImeFrameEvents::default());
            cmd
        });
        match ime_cmd {
            Some(ImeSyncCommand::Open { text, is_search }) => {
                self.state.last_ime_focused = true;
                self.state.platform.open_ime(&text, is_search);
            }
            Some(ImeSyncCommand::SyncText(text)) => {
                self.state.platform.sync_ime_text(&text);
            }
            None | Some(ImeSyncCommand::None) => {
                let wants_kb = ctx.egui_wants_keyboard_input();
                if wants_kb != self.state.last_ime_focused {
                    self.state.last_ime_focused = wants_kb;
                    if !wants_kb {
                        self.state.platform.set_soft_keyboard(false);
                    }
                }
            }
        }
        // 9. Notify Android host to reveal the SurfaceView once at least one full GL frame
        // has completed `paint_and_update_textures` + `swap_buffers` (prevents black launch flash).
        self.rendered_frames = self.rendered_frames.saturating_add(1);
        if !self.first_frame_notified {
            if self.rendered_frames >= 2 {
                self.first_frame_notified = true;
                self.state.platform.notify_first_frame_presented();
            } else {
                ctx.request_repaint();
            }
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.state.flush_persistence();
    }
}

fn route_ui_salt(route: &Route, visit_id: u64) -> Id {
    let base = match route {
        // Root preserves Home/Mine scroll & carousel offsets across sub-page visits.
        Route::Root => return Id::unique("route_root"),
        Route::LocalMusic => Id::unique("route_local_music"),
        Route::Favorites => Id::unique("route_favorites"),
        Route::Recent => Id::unique("route_recent"),
        Route::AlbumDetail { title, artist, .. } => {
            Id::unique(("route_album_detail", title, artist))
        }
        Route::FolderDetail { path, .. } => Id::unique(("route_folder_detail", path)),
        Route::LocalFolders => Id::unique("route_local_folders"),
        Route::UserPlaylistDetail(id) => Id::unique(("route_user_pl", id)),
        Route::OnlineSources => Id::unique("route_online_sources"),
        Route::Search => Id::unique("route_search"),
        Route::Settings => Id::unique("route_settings"),
        Route::About => Id::unique("route_about"),
        Route::OpenSourceLicenses => Id::unique("route_licenses"),
        Route::NeteaseHub => Id::unique("route_ncm_hub"),
        Route::NeteaseDaily => Id::unique("route_ncm_daily"),
        Route::NeteasePlaylistDetail(m) => Id::unique(("route_ncm_pl", m.id)),
        Route::NeteaseAlbumDetail(m) => Id::unique(("route_ncm_alb", m.id)),
        Route::QqMusicLibrary => Id::unique("route_qq_lib"),
    };
    base.with(visit_id)
}

/// Renders a route inside an explicit, parent-independent `Ui` scope ID (`UiBuilder::scope_id`)
/// so its internal widgets (especially `ScrollArea` offsets) preserve identical state whether
/// rendered idle, under a route transition `with_visual_transform`, or beneath Now Playing.
fn render_route_in_stable_scope<R>(
    ui: &mut Ui,
    full_rect: Rect,
    route_id: Id,
    transform: Option<TSTransform>,
    clip_rect: Option<Rect>,
    opacity: f32,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> R {
    let run_inside = |parent: &mut Ui| -> R {
        let mut child = parent.new_child(UiBuilder::new().scope_id(route_id).max_rect(full_rect));
        if let Some(clip) = clip_rect {
            child.set_clip_rect(clip);
        }
        if opacity < 0.999 {
            child.multiply_opacity(opacity);
        }
        add_contents(&mut child)
    };

    if let Some(tf) = transform {
        let mut host = ui.new_child(
            UiBuilder::new()
                .id_salt(("route_tf_host", route_id))
                .max_rect(full_rect),
        );
        host.with_visual_transform(tf, run_inside).inner
    } else {
        run_inside(ui)
    }
}

fn render_route_content(ui: &mut Ui, route: &Route, state: &mut BusicState, theme: &BusicTheme) {
    match route {
        Route::Root => show_root_screen(ui, state, theme),
        Route::LocalMusic => show_local_music(ui, state, theme),
        Route::Favorites => show_favorites(ui, state, theme),
        Route::Recent => show_recent(ui, state, theme),
        Route::AlbumDetail {
            title,
            artist,
            tracks,
            cover_uri,
        } => show_album_detail(
            ui,
            title,
            artist,
            tracks,
            cover_uri.as_deref(),
            state,
            theme,
        ),
        Route::FolderDetail { name, path } => show_folder_detail(ui, name, path, state, theme),
        Route::LocalFolders => show_local_folders(ui, state, theme),
        Route::UserPlaylistDetail(id) => show_user_playlist_detail(ui, id, state, theme),
        Route::OnlineSources => show_online_sources(ui, state, theme),
        Route::Search => show_search(ui, state, theme),
        Route::Settings => show_settings(ui, state, theme),
        Route::About => show_about(ui, state, theme),
        Route::OpenSourceLicenses => show_open_source_licenses(ui, state, theme),
        Route::NeteaseHub => show_netease_hub(ui, state, theme),
        Route::NeteaseDaily => show_netease_daily(ui, state, theme),
        Route::NeteasePlaylistDetail(meta) => show_netease_playlist_detail(ui, meta, state, theme),
        Route::NeteaseAlbumDetail(meta) => show_netease_album_detail(ui, meta, state, theme),
        Route::QqMusicLibrary => show_qq_library(ui, state, theme),
    }
}

/// Renders the active route with Material 3 Container Transform (Shared Element) when opening
/// or returning from cards, and Material 3 Shared-Axis / Predictive-Back slide+scale transitions
/// for standard sub-screens.
fn render_route_with_transitions(
    ui: &mut Ui,
    state: &mut BusicState,
    theme: &BusicTheme,
    now_s: f64,
) {
    let full_rect = ui.max_rect();
    let ctx = ui.ctx().clone();

    let active_tr = if let Some(tr) = state.route_transition.as_mut() {
        let start = *tr.start_time.get_or_insert(now_s);
        let raw = (tr.start_progress + ((now_s - start) as f32 / tr.duration_s.max(0.08)))
            .clamp(0.0, 1.0);
        tr.last_progress = raw;
        if raw >= 1.0 {
            let finished_back_card = (!tr.is_forward)
                .then(|| tr.origin.as_ref().map(|o| o.card_key.clone()))
                .flatten();
            state.route_transition = None;
            if let Some(card_key) = finished_back_card {
                state.card_reveal = Some(CardRevealFade {
                    card_key,
                    start_time: now_s,
                    duration_s: 0.24,
                });
                ctx.request_repaint();
            }
            None
        } else {
            ctx.request_repaint();
            Some((
                tr.bg_route.clone(),
                tr.bg_visit_id,
                tr.fg_route.clone(),
                tr.fg_visit_id,
                tr.is_forward,
                tr.origin.clone(),
                raw,
            ))
        }
    } else {
        // Clear finished post-landing non-shared reveal fade
        if let Some(rev) = state.card_reveal.as_ref() {
            if (now_s - rev.start_time) as f32 >= rev.duration_s {
                state.card_reveal = None;
            }
        }
        None
    };

    let Some((bg_route, bg_visit_id, fg_route, fg_visit_id, is_forward, origin, raw)) = active_tr
    else {
        let route = state.current_route().clone();
        let visit_id = state.current_route_visit_id();
        let route_id = route_ui_salt(&route, visit_id);
        render_route_in_stable_scope(ui, full_rect, route_id, None, None, 1.0, |child| {
            render_route_content(child, &route, state, theme);
        });
        // Kick off the newly queued forward/back transition on the very next frame (0ms lag)
        if state.route_transition.is_some() {
            ctx.request_repaint();
        }
        return;
    };

    // Normalized foreground openness `e`: 0.0 = fully on background, 1.0 = foreground covers viewport
    let e = if is_forward {
        if origin.is_some() {
            // Smooth expressive Container Transform curve so flying shared covers remain clearly legible
            m3_emphasized_standard(raw)
        } else {
            m3_emphasized_decelerate(raw)
        }
    } else {
        1.0 - m3_emphasized_standard(raw)
    };

    // 1. Background Screen Layer (gently recedes beneath the morphing container or sliding sheet)
    {
        let bg_tf = if origin.is_some() {
            let s = egui::lerp(1.0f32..=0.958, e);
            let c = full_rect.center().to_vec2();
            TSTransform::new(c * (1.0 - s), s)
        } else {
            let dx = -full_rect.width() * 0.14 * e;
            TSTransform::from_translation(vec2(dx, 0.0))
        };

        let bg_id = route_ui_salt(&bg_route, bg_visit_id);
        render_route_in_stable_scope(
            ui,
            full_rect,
            bg_id,
            Some(bg_tf),
            Some(bg_tf.inverse() * full_rect),
            1.0,
            |child| {
                render_route_content(child, &bg_route, state, theme);
            },
        );

        // Subtle Material 3 dim scrim + stray-touch blocker over receding background screen
        let scrim_max = if origin.is_some() {
            if theme.dark { 108.0 } else { 54.0 }
        } else if theme.dark {
            80.0
        } else {
            38.0
        };
        let scrim_a = (e * scrim_max).round().clamp(0.0, 200.0) as u8;
        if scrim_a > 0 {
            ui.painter().rect_filled(
                full_rect,
                CornerRadius::ZERO,
                Color32::from_rgba_unmultiplied(0, 0, 0, scrim_a),
            );
        }
        let _ = ui.interact(full_rect, Id::unique("route_tr_bg_guard"), Sense::click());
    }

    // 2. Foreground Screen Layer
    if let Some(orig) = origin {
        render_container_transform_fg(
            ui,
            full_rect,
            &fg_route,
            fg_visit_id,
            is_forward,
            &orig,
            e,
            state,
            theme,
        );
    } else {
        render_shared_axis_fg(
            ui,
            full_rect,
            &fg_route,
            fg_visit_id,
            is_forward,
            e,
            state,
            theme,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn render_container_transform_fg(
    ui: &mut Ui,
    full_rect: Rect,
    fg_route: &Route,
    fg_visit_id: u64,
    is_forward: bool,
    orig: &SharedElementOrigin,
    e: f32,
    state: &mut BusicState,
    theme: &BusicTheme,
) {
    let bounds = full_rect.expand(48.0);
    // Forward launches seamlessly from the exact click-frame rect; Back always lands on the exact unpressed resting rect!
    let base_rect = if is_forward {
        orig.launch_rect
    } else {
        orig.card_rect
    };
    let src_rect = Rect::from_min_max(
        pos2(
            base_rect.min.x.clamp(bounds.left(), bounds.right()),
            base_rect.min.y.clamp(bounds.top(), bounds.bottom()),
        ),
        pos2(
            base_rect.max.x.clamp(bounds.left(), bounds.right()),
            base_rect.max.y.clamp(bounds.top(), bounds.bottom()),
        ),
    );

    let morph_rect = lerp_rect(src_rect, full_rect, e);
    let morph_r = egui::lerp(orig.corner_radius..=0.0, e);

    // Floating elevation shadow peaks gracefully in mid-flight
    let shadow_e = (e * std::f32::consts::PI).sin() * 0.85;
    if shadow_e > 0.04 {
        paint_elevation_shadow(
            ui.painter(),
            morph_rect,
            morph_r,
            shadow_e,
            Color32::BLACK,
            theme.dark,
        );
    }

    // Morphing tonal container surface (`source_fill -> theme.surface`)
    let fill_t = if is_forward {
        smoothstep(0.05, 0.56, e)
    } else {
        smoothstep(0.12, 0.72, e)
    };
    let surface_col = lerp_color(orig.container_fill, theme.surface, fill_t);
    ui.painter().rect_filled(
        morph_rect,
        CornerRadius::same(morph_r.round().clamp(0.0, 255.0) as u8),
        surface_col,
    );

    // Destination screen content anchored cleanly to top-center of `morph_rect` and strictly clipped
    let content_alpha = if is_forward {
        smoothstep(0.14, 0.66, e)
    } else {
        smoothstep(0.24, 0.84, e)
    };
    let should_layout_fg = content_alpha > 0.01 || orig.artwork.is_some();
    if should_layout_fg {
        let scale = egui::lerp(0.86f32..=1.0, e);
        let anchor_src = pos2(full_rect.center().x, full_rect.top());
        let anchor_dst = pos2(morph_rect.center().x, morph_rect.top());
        let content_tf =
            TSTransform::new(anchor_dst.to_vec2() - anchor_src.to_vec2() * scale, scale);
        let clip_in_src = content_tf.inverse() * morph_rect;

        let fg_id = route_ui_salt(fg_route, fg_visit_id);
        render_route_in_stable_scope(
            ui,
            full_rect,
            fg_id,
            Some(content_tf),
            Some(clip_in_src),
            content_alpha.max(0.001),
            |child| {
                render_route_content(child, fg_route, state, theme);
            },
        );
    }

    // Shared Element Hero 1: Flying cover artwork seamlessly bridging source card <-> detail header
    if let Some(art) = &orig.artwork {
        let art_src_rect = if is_forward {
            art.launch_rect
        } else {
            art.rect
        };
        let dest_art = state
            .route_transition
            .as_ref()
            .and_then(|tr| tr.dest_art_rect);
        if let Some((dest_rect, dest_r)) = dest_art {
            if dest_rect.intersects(full_rect) {
                let fly_rect = lerp_rect(art_src_rect, dest_rect, e);
                let fly_r = egui::lerp(art.radius..=dest_r, e);
                paint_artwork_rect_parallax(
                    ui,
                    fly_rect,
                    fly_r,
                    0.0,
                    1.0,
                    art.cover_url.as_deref(),
                    art.track_uri.as_deref(),
                    art.file_path.as_deref(),
                    art.palette,
                    &mut state.artwork,
                );
            }
        } else {
            let art_alpha = 1.0 - smoothstep(0.06, 0.48, e);
            if art_alpha > 0.02 {
                paint_artwork_rect_parallax(
                    ui,
                    morph_rect,
                    morph_r,
                    0.0,
                    art_alpha,
                    art.cover_url.as_deref(),
                    art.track_uri.as_deref(),
                    art.file_path.as_deref(),
                    art.palette,
                    &mut state.artwork,
                );
            }
        }
    }

    // Shared Element Hero 2: Morphing Bento / Card emblem & title choreography
    if let Some(badge) = &orig.badge {
        let badge_alpha = 1.0 - smoothstep(0.04, 0.44, e);
        if badge_alpha > 0.02 {
            let p = ui.painter().with_clip_rect(morph_rect);
            let target_c = pos2(
                morph_rect.left() + 42.0,
                morph_rect.top() + state.insets.top.max(8.0) + 26.0,
            );
            let bc = pos2(
                egui::lerp(badge.center.x..=target_c.x, e),
                egui::lerp(badge.center.y..=target_c.y, e),
            );
            let br = badge.radius * egui::lerp(1.0..=0.82, e);
            let bg = badge.bg.gamma_multiply(badge_alpha);
            let fg = badge.fg.gamma_multiply(badge_alpha);

            match badge.shape {
                SharedBadgeShape::Scallop8 => {
                    let live_ang = peek_phase(ui.ctx(), Id::unique("home_scallop_phase"));
                    paint_scallop(&p, bc, br, br * (21.0 / 24.5), 8, live_ang, bg);
                }
                SharedBadgeShape::Cookie4 => {
                    let c_phase = peek_phase(ui.ctx(), Id::unique("home_cookie_phase"));
                    let rock = 0.39 + 0.14 * (c_phase * 2.0).sin();
                    paint_scallop(&p, bc, br, br * (15.0 / 17.8), 4, rock, bg);
                }
                SharedBadgeShape::Squircle => {
                    p.rect_filled(
                        Rect::from_center_size(bc, vec2(br * 2.0, br * 2.0)),
                        CornerRadius::same((br * 0.70).round().clamp(4.0, 24.0) as u8),
                        bg,
                    );
                }
                SharedBadgeShape::Circle => {
                    p.circle_filled(bc, br, bg);
                }
            }
            paint_icon(&p, bc, br * 0.88, badge.icon, fg);

            if !badge.title.is_empty() {
                let title_dst = pos2(
                    morph_rect.left() + 72.0,
                    morph_rect.top() + state.insets.top.max(8.0) + 26.0,
                );
                let tp = pos2(
                    egui::lerp(badge.title_pos.x..=title_dst.x, e),
                    egui::lerp(badge.title_pos.y..=title_dst.y, e),
                );
                paint_bold_text(
                    &p,
                    tp,
                    Align2::LEFT_CENTER,
                    &badge.title,
                    egui::lerp(badge.title_size..=20.0, e),
                    badge.title_color.gamma_multiply(badge_alpha),
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_shared_axis_fg(
    ui: &mut Ui,
    full_rect: Rect,
    fg_route: &Route,
    fg_visit_id: u64,
    is_forward: bool,
    e: f32,
    state: &mut BusicState,
    theme: &BusicTheme,
) {
    let (scale, dx, alpha, corner_r) = if is_forward {
        (
            egui::lerp(0.965f32..=1.0, e),
            full_rect.width() * 0.24 * (1.0 - e),
            smoothstep(0.0, 0.45, e),
            egui::lerp(18.0f32..=0.0, e),
        )
    } else {
        // Predictive-back style exit: stays crisp while gliding off to the right, then cleanly dissolves
        (
            egui::lerp(0.92f32..=1.0, e),
            full_rect.width() * 0.42 * (1.0 - e),
            smoothstep(0.0, 0.36, e),
            egui::lerp(28.0f32..=0.0, e),
        )
    };

    let dst_center = full_rect.center() + vec2(dx, 0.0);
    let fg_tf = TSTransform::new(
        dst_center.to_vec2() - full_rect.center().to_vec2() * scale,
        scale,
    );
    let card_rect = Rect::from_center_size(dst_center, full_rect.size() * scale);

    // Subtle elevation shadow & crisp rounded page backing while sliding
    let shadow_e = (e * std::f32::consts::PI).sin() * 0.72;
    if shadow_e > 0.03 {
        paint_elevation_shadow(
            ui.painter(),
            card_rect,
            corner_r,
            shadow_e,
            Color32::BLACK,
            theme.dark,
        );
    }
    ui.painter().rect_filled(
        card_rect,
        CornerRadius::same(corner_r.round().clamp(0.0, 255.0) as u8),
        theme.surface.gamma_multiply(alpha),
    );

    if alpha > 0.01 {
        let clip_in_src = fg_tf.inverse() * card_rect;
        let fg_id = route_ui_salt(fg_route, fg_visit_id);
        render_route_in_stable_scope(
            ui,
            full_rect,
            fg_id,
            Some(fg_tf),
            Some(clip_in_src),
            alpha,
            |child| {
                render_route_content(child, fg_route, state, theme);
            },
        );
    }
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub fn android_main(app: android_activity::AndroidApp) {
    use std::sync::OnceLock;
    static LOGGER_ONCE: OnceLock<()> = OnceLock::new();
    LOGGER_ONCE.get_or_init(|| {
        android_logger::init_once(
            android_logger::Config::default()
                .with_max_level(log::LevelFilter::Info)
                .with_tag("Busic"),
        );
        std::panic::set_hook(Box::new(|info| {
            log::error!("Busic Rust panic: {info}");
        }));
    });

    log::info!("Starting Busic pure-Rust Android native application (MD3E)");
    let platform = crate::platform::android::AndroidPlatform::new(app.clone());
    let options = eframe::NativeOptions {
        android_app: Some(app),
        ..Default::default()
    };

    if let Err(err) = eframe::run_native(
        "Busic",
        options,
        Box::new(move |cc| Ok(Box::new(BusicApp::new(cc, platform)))),
    ) {
        log::error!("eframe android_main terminated with error: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sub_screen_ui_salts_reset_across_visits_while_root_stays_stable() {
        assert_eq!(
            route_ui_salt(&Route::Root, 0),
            route_ui_salt(&Route::Root, 42)
        );
        assert_ne!(
            route_ui_salt(&Route::Settings, 1),
            route_ui_salt(&Route::Settings, 2)
        );
        assert_ne!(
            route_ui_salt(&Route::LocalMusic, 1),
            route_ui_salt(&Route::LocalMusic, 2)
        );
    }

    #[test]
    fn scroll_offset_stays_identical_across_idle_and_visual_transform_transitions() {
        use egui::{RawInput, ScrollArea};

        let ctx = egui::Context::default();
        let viewport = Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 800.0));
        let root_id = route_ui_salt(&Route::Root, 0);

        let render_scroll = |ui: &mut Ui, set_offset: Option<f32>| -> (Id, f32) {
            let mut sa = ScrollArea::vertical()
                .id_salt("home_scroll_v")
                .auto_shrink([false, false]);
            if let Some(y) = set_offset {
                sa = sa.vertical_scroll_offset(y);
            }
            let out = sa.show(ui, |ui| {
                ui.allocate_space(vec2(380.0, 2400.0));
            });
            (out.id, out.state.clamped_offset().y)
        };

        let input = RawInput {
            screen_rect: Some(viewport),
            ..Default::default()
        };

        // Frame 1 (Idle): scroll Root down to 420.0
        let mut idle_result = (Id::NULL, 0.0);
        let mut out = ctx.run_ui(input.clone(), |ui| {
            CentralPanel::default().show(ui, |ui| {
                let full = ui.max_rect();
                idle_result =
                    render_route_in_stable_scope(ui, full, root_id, None, None, 1.0, |c| {
                        render_scroll(c, Some(420.0))
                    });
            });
        });
        out.textures_delta.clear();
        assert!((idle_result.1 - 420.0).abs() < 0.5);

        // Frame 2 (Transition + outer Now Playing visual transform): MUST keep exact ID & 420.0 offset
        let mut tr_result = (Id::NULL, 0.0);
        let mut out = ctx.run_ui(input.clone(), |ui| {
            CentralPanel::default().show(ui, |ui| {
                let full = ui.max_rect();
                let np_tf = TSTransform::new(vec2(10.0, 20.0), 0.95);
                let bg_tf = TSTransform::new(vec2(8.0, 16.0), 0.958);
                let mut host = ui.new_child(UiBuilder::new().id_salt("np_bg_host").max_rect(full));
                host.with_visual_transform(np_tf, |ui| {
                    tr_result = render_route_in_stable_scope(
                        ui,
                        full,
                        root_id,
                        Some(bg_tf),
                        Some(bg_tf.inverse() * full),
                        1.0,
                        |c| render_scroll(c, None),
                    );
                });
            });
        });
        out.textures_delta.clear();
        assert_eq!(tr_result.0, idle_result.0);
        assert!(
            (tr_result.1 - 420.0).abs() < 0.5,
            "Scroll offset jumped during transition: expected 420.0, got {}",
            tr_result.1
        );

        // Frame 3 (Return to Idle): MUST stay at 420.0 with zero snap/jump
        let mut settled_result = (Id::NULL, 0.0);
        let mut out = ctx.run_ui(input.clone(), |ui| {
            CentralPanel::default().show(ui, |ui| {
                let full = ui.max_rect();
                settled_result =
                    render_route_in_stable_scope(ui, full, root_id, None, None, 1.0, |c| {
                        render_scroll(c, None)
                    });
            });
        });
        out.textures_delta.clear();
        assert_eq!(settled_result.0, idle_result.0);
        assert!((settled_result.1 - 420.0).abs() < 0.5);

        // Frame 4 (Sub-page re-entry with fresh visit_id): MUST still reset to top (0.0)
        let sub_v1 = route_ui_salt(&Route::Settings, 1);
        let sub_v2 = route_ui_salt(&Route::Settings, 2);
        let mut sub1_offset = 0.0;
        let mut out = ctx.run_ui(input.clone(), |ui| {
            CentralPanel::default().show(ui, |ui| {
                let full = ui.max_rect();
                sub1_offset =
                    render_route_in_stable_scope(ui, full, sub_v1, None, None, 1.0, |c| {
                        render_scroll(c, Some(300.0)).1
                    });
            });
        });
        out.textures_delta.clear();
        assert!((sub1_offset - 300.0).abs() < 0.5);

        let mut sub2_offset = -1.0;
        let mut out = ctx.run_ui(input, |ui| {
            CentralPanel::default().show(ui, |ui| {
                let full = ui.max_rect();
                sub2_offset =
                    render_route_in_stable_scope(ui, full, sub_v2, None, None, 1.0, |c| {
                        render_scroll(c, None).1
                    });
            });
        });
        out.textures_delta.clear();
        assert!(sub2_offset.abs() < 0.5);
    }
}
