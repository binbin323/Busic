use busic_core::model::{AudioTrack, palette_for_seed};
use egui::scroll_area::{ScrollBarVisibility, ScrollSource};
use egui::{
    Align2, Color32, CornerRadius, Id, Margin, Rect, ScrollArea, Sense, Ui, pos2, vec2,
};

use crate::platform::PermissionKind;
use crate::state::{
    BusicState, Route, SharedArtworkHero, SharedBadgeHero, SharedBadgeShape, SharedElementOrigin,
};
use crate::ui::components::{
    paint_artwork_rect, paint_artwork_rect_parallax, paint_bold_text, paint_medium_text,
    section_header, truncate_to_width,
};
use crate::ui::home::{fade_c, tonal_badge_pair};
use crate::ui::icons::{Icon, paint_icon, paint_icon_rotated};
use crate::ui::motion::{SpringSpec, advance_phase, animate_spring, stagger_entrance};
use crate::ui::shapes::{
    paint_home_ambient_aura, paint_mini_live_bars, paint_scallop, paint_top_scrim,
    segmented_item_radius,
};
use crate::ui::theme::{BusicTheme, font_bold, font_medium, font_regular};

#[derive(Clone, Copy, PartialEq, Eq)]
enum CloudPlaylistFilter {
    Netease,
    Qq,
}

pub fn show_mine_tab(ui: &mut Ui, state: &mut BusicState, theme: &BusicTheme) {
    let ctx = ui.ctx().clone();
    if crate::ui::now_playing::is_now_playing_fully_opaque(&ctx) {
        return;
    }

    let now_s = ctx.input(|i| i.time);
    let is_playing = state.playback.is_playing;

    // Gentle staggered entrance synced to app-open epoch (no repetitive bounce on every tab switch)
    let epoch = state.home_entrance_epoch;
    let enter_scope = Id::unique("mine_stagger");
    let e_header = stagger_entrance(&ctx, enter_scope, epoch, 0, 0.05);
    let e_hero = stagger_entrance(&ctx, enter_scope, epoch, 1, 0.05);
    let e_bento = stagger_entrance(&ctx, enter_scope, epoch, 2, 0.05);
    let e_cloud = stagger_entrance(&ctx, enter_scope, epoch, 3, 0.05);
    let e_user_pl = stagger_entrance(&ctx, enter_scope, epoch, 4, 0.05);
    let e_cloud_pl = stagger_entrance(&ctx, enter_scope, epoch, 5, 0.05);

    let aura_phase = advance_phase(
        &ctx,
        Id::unique("mine_aura_phase"),
        if is_playing { 0.44 } else { 0.18 },
    );
    let emblem_phase = advance_phase(
        &ctx,
        Id::unique("mine_emblem_phase"),
        if is_playing { 0.52 } else { 0.14 },
    );
    let scan_spin = advance_phase(
        &ctx,
        Id::unique("mine_scan_spin"),
        if state.local_scanning || state.netease_loading || state.qq_loading {
            4.8
        } else {
            0.0
        },
    );

    let scroll_y = ctx.data(|d| d.get_temp::<f32>(Id::unique("mine_scroll_y")).unwrap_or(0.0));
    let full_rect = ui.max_rect();
    let aura_h = 310.0 + state.insets.top;
    let aura_rect = Rect::from_min_size(
        pos2(full_rect.left(), full_rect.top() - scroll_y * 0.35),
        vec2(full_rect.width(), aura_h),
    );
    let aura_fade = (1.0 - scroll_y / 260.0).clamp(0.0, 1.0);
    paint_home_ambient_aura(ui.painter(), aura_rect, theme, aura_phase, aura_fade);

    let bottom_pad = state.insets.bottom
        + if state.playback.current_track.is_some() {
            156.0
        } else {
            86.0
        };
    let hidden_key = state.hidden_source_card_key().map(|s| s.to_string());

    let scroll_out = ScrollArea::vertical()
        .id_salt("mine_scroll_v")
        .scroll_bar_visibility(ScrollBarVisibility::AlwaysHidden)
        .auto_shrink([false, false])
        .scroll_source(if state.is_route_transitioning() {
            ScrollSource::NONE
        } else {
            ScrollSource::ALL
        })
        .show(ui, |ui| {
            ui.add_space(state.insets.top + 10.0);
            egui::Frame::new()
                .inner_margin(Margin::symmetric(16, 0))
                .show(ui, |ui| {
                    let avail = ui.available_width();

                    // ===== 1. Unified Kinetic Editorial Header =====
                    render_mine_header(ui, state, theme, now_s, is_playing, e_header);

                    ui.add_space(14.0);

                    // ===== 2. Personal Music Space Hero Overview Card =====
                    let all_tracks = state.all_library_tracks();
                    let local_count = state.filtered_local_tracks().len();
                    let fav_count = state.favorite_tracks().len();
                    let recent_count = state.recent_tracks().len();
                    let folder_count = state.local_folders().len();
                    let source_count = state.online_sources.len();
                    let total_playlists = state.user_playlists.len()
                        + state.netease_playlists.len()
                        + state.qq_playlists.len();

                    render_personal_hero(
                        ui,
                        avail,
                        state,
                        theme,
                        &all_tracks,
                        local_count,
                        fav_count,
                        total_playlists,
                        emblem_phase,
                        scan_spin,
                        e_hero,
                        hidden_key.as_deref(),
                    );

                    ui.add_space(12.0);

                    // ===== 3. Sculpted 2x2 Personal Library Bento Hub =====
                    render_library_bento_grid(
                        ui,
                        avail,
                        state,
                        theme,
                        fav_count,
                        recent_count,
                        folder_count,
                        source_count,
                        e_bento,
                        hidden_key.as_deref(),
                    );

                    ui.add_space(22.0);

                    // ===== 4. Connected Cloud Services (Full-Row Interactive Segmented Cards) =====
                    render_cloud_accounts_section(ui, avail, state, theme, e_cloud);

                    ui.add_space(22.0);

                    // ===== 5. User-Created Playlists (2x2 Cover Mosaic + Quick Play + Interactive Empty Card) =====
                    render_user_playlists_section(
                        ui,
                        avail,
                        state,
                        theme,
                        e_user_pl,
                        hidden_key.as_deref(),
                    );

                    // ===== 6. Unified Cloud Playlists Preview (Supports Both Connected Sources) =====
                    if !state.netease_playlists.is_empty() || !state.qq_playlists.is_empty() {
                        ui.add_space(22.0);
                        render_cloud_playlists_section(
                            ui,
                            avail,
                            state,
                            theme,
                            e_cloud_pl,
                            hidden_key.as_deref(),
                        );
                    }

                    ui.add_space(bottom_pad);
                });
        });

    let new_scroll_y = scroll_out.state.clamped_offset().y;
    ctx.data_mut(|d| {
        d.insert_temp(Id::unique("mine_scroll_y"), new_scroll_y);
    });

    // Smooth status-bar top fade scrim matching Home
    let top_scrim_op = animate_spring(
        &ctx,
        Id::unique("mine_top_scrim_op"),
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

fn render_mine_header(
    ui: &mut Ui,
    state: &mut BusicState,
    theme: &BusicTheme,
    now_s: f64,
    is_playing: bool,
    enter: f32,
) {
    let ctx = ui.ctx().clone();
    let a = enter.clamp(0.0, 1.0);
    let dy = (1.0 - enter) * 20.0;
    let hdr_w = ui.available_width();
    let (hdr_rect, _) = ui.allocate_exact_size(vec2(hdr_w, 48.0), Sense::hover());

    if a <= 0.02 {
        return;
    }

    let title_str = state.t("我的", "Mine");
    let word_pos = pos2(hdr_rect.left(), hdr_rect.center().y + dy);
    let word_w = ui
        .painter()
        .layout_no_wrap(title_str.to_string(), font_bold(34.0), fade_c(theme.on_surface, a))
        .size()
        .x;
    paint_bold_text(
        ui.painter(),
        word_pos,
        Align2::LEFT_CENTER,
        title_str,
        34.0,
        fade_c(theme.on_surface, a),
    );

    // Live audio pulse pill when a track is loaded (tap -> Now Playing)
    let has_track = state.playback.current_track.is_some();
    let pulse_vis = animate_spring(
        &ctx,
        Id::unique("mine_hdr_pulse_vis"),
        if has_track { 1.0 } else { 0.0 },
        SpringSpec::DEFAULT_SPATIAL,
    );
    if pulse_vis > 0.05 {
        let pill_w = 38.0 * pulse_vis.clamp(0.0, 1.1);
        let pill_h = 26.0 * pulse_vis.clamp(0.0, 1.05);
        let pill_c = pos2(
            hdr_rect.left() + word_w + 12.0 + pill_w * 0.5,
            hdr_rect.center().y + 2.0 + dy,
        );
        let pill_r = Rect::from_center_size(pill_c, vec2(pill_w, pill_h));
        let pill_resp = ui.interact(pill_r, Id::unique("mine_hdr_pulse_btn"), Sense::click());
        let pill_sc = animate_spring(
            &ctx,
            Id::unique("mine_hdr_pulse_sc"),
            if pill_resp.is_pointer_button_down_on() {
                0.88
            } else {
                1.0
            },
            SpringSpec::FAST_SPATIAL,
        );
        let draw_pill = Rect::from_center_size(pill_r.center(), pill_r.size() * pill_sc);
        let pill_bg = fade_c(
            if is_playing {
                theme.primary_container
            } else {
                theme.surface_container_high
            },
            a,
        );
        let pill_fg = fade_c(
            if is_playing {
                theme.on_primary_container
            } else {
                theme.on_surface_variant
            },
            a,
        );
        ui.painter().rect_filled(
            draw_pill,
            CornerRadius::same((draw_pill.height() * 0.5).round() as u8),
            pill_bg,
        );
        paint_mini_live_bars(ui.painter(), draw_pill.center(), now_s, is_playing, pill_fg);
        if pill_resp.clicked() && has_track {
            state.show_now_playing = true;
        }
    }

    // Right circular MD3 tonal Search & rotating-gear Settings buttons
    let set_center = pos2(hdr_rect.right() - 22.0, hdr_rect.center().y + dy);
    let src_center = pos2(set_center.x - 52.0, hdr_rect.center().y + dy);
    let btn_bg = fade_c(theme.surface_container_high, a);

    let src_rect = Rect::from_center_size(src_center, vec2(44.0, 44.0));
    let src_resp = ui.interact(src_rect, Id::unique("mine_hdr_search"), Sense::click());
    let src_sc = animate_spring(
        &ctx,
        Id::unique("mine_hdr_search_sc"),
        if src_resp.is_pointer_button_down_on() {
            0.88
        } else {
            1.0
        },
        SpringSpec::FAST_SPATIAL,
    );
    ui.painter().circle_filled(src_center, 22.0 * src_sc, btn_bg);
    paint_icon(
        ui.painter(),
        src_center,
        19.0 * src_sc,
        Icon::Search,
        fade_c(theme.on_surface_variant, a),
    );
    if src_resp.clicked() {
        state.navigate(Route::Search);
    }

    let set_rect = Rect::from_center_size(set_center, vec2(44.0, 44.0));
    let set_resp = ui.interact(set_rect, Id::unique("mine_hdr_settings"), Sense::click());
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
            + if set_resp.is_pointer_button_down_on() || set_resp.hovered() {
                0.75
            } else {
                0.0
            },
        SpringSpec::GENTLE_ENTRANCE,
    );
    ui.painter().circle_filled(set_center, 22.0 * set_sc, btn_bg);
    paint_icon_rotated(
        ui.painter(),
        set_center,
        19.0 * set_sc,
        Icon::Settings,
        gear_rot,
        fade_c(theme.on_surface_variant, a),
    );
    if set_resp.clicked() {
        state.navigate(Route::Settings);
    }
}

#[allow(clippy::too_many_arguments)]
fn render_personal_hero(
    ui: &mut Ui,
    avail: f32,
    state: &mut BusicState,
    theme: &BusicTheme,
    all_tracks: &[AudioTrack],
    local_count: usize,
    fav_count: usize,
    total_playlists: usize,
    emblem_phase: f32,
    scan_spin: f32,
    enter: f32,
    hidden_key: Option<&str>,
) {
    let ctx = ui.ctx().clone();
    let a = enter.clamp(0.0, 1.0);
    let dy = (1.0 - enter) * 28.0;
    let enter_sc = 0.92 + 0.08 * a;

    let hero_h = 154.0;
    let (slot, _) = ui.allocate_exact_size(vec2(avail, hero_h), Sense::hover());
    if a <= 0.02 {
        return;
    }

    let draw_rect = Rect::from_center_size(
        slot.center() + vec2(0.0, dy),
        slot.size() * enter_sc,
    );

    let card_bg = if theme.dark {
        theme.surface_container_high
    } else {
        theme.surface_container_low
    };
    ui.painter()
        .rect_filled(draw_rect, CornerRadius::same(28), fade_c(card_bg, a));

    // Resolve active primary user profile (prefers signed-in cloud account avatar + nickname)
    let (display_name, avatar_url, status_badge, is_vip) = if let Some(acc) = &state.netease_account
    {
        let badge = if state.qq_session.is_some() {
            state.t("双云端已连接", "2 Cloud Accounts")
        } else {
            state.t("云端已连接", "Cloud Synced")
        };
        (
            acc.nickname.clone(),
            acc.avatar_url.clone(),
            badge,
            acc.vip_type > 0,
        )
    } else if let Some(sess) = &state.qq_session {
        (
            sess.account.nickname.clone(),
            sess.account.avatar_url.clone(),
            state.t("云端已连接", "Cloud Synced"),
            false,
        )
    } else {
        let badge = if local_count > 0 {
            state.t("本地纯净曲库", "Local Music Library")
        } else {
            state.t("点击右侧扫描本地音频", "Tap to scan local audio")
        };
        (
            state.t("我的音乐空间", "My Music Space").to_string(),
            None,
            badge,
            false,
        )
    };

    let (p_bg, p_fg) = tonal_badge_pair(
        theme.primary_container,
        theme.primary,
        theme.on_primary,
        theme.on_primary_container,
    );

    // Top-left avatar / rotating geometric emblem
    let avatar_c = pos2(draw_rect.left() + 42.0, draw_rect.top() + 42.0);
    if let Some(url) = avatar_url.as_deref().filter(|s| !s.trim().is_empty()) {
        // Subtle tonal halo behind circular avatar
        ui.painter().circle_filled(
            avatar_c,
            26.0,
            fade_c(theme.primary_container, a),
        );
        let av_rect = Rect::from_center_size(avatar_c, vec2(48.0, 48.0));
        paint_artwork_rect_parallax(
            ui,
            av_rect,
            24.0,
            0.0,
            a,
            Some(url),
            None,
            None,
            palette_for_seed(&display_name),
            &mut state.artwork,
        );
        // Active connected status dot
        let dot_c = pos2(avatar_c.x + 17.5, avatar_c.y + 17.5);
        ui.painter().circle_filled(dot_c, 6.2, fade_c(card_bg, a));
        ui.painter()
            .circle_filled(dot_c, 4.2, fade_c(theme.local_green, a));
    } else {
        paint_scallop(
            ui.painter(),
            avatar_c,
            25.0,
            21.5,
            8,
            emblem_phase,
            fade_c(theme.primary_container, a),
        );
        paint_icon(
            ui.painter(),
            avatar_c,
            20.0,
            Icon::Headphones,
            fade_c(theme.on_primary_container, a),
        );
    }

    // Top-right quick Shuffle / Scan action pill
    let has_tracks = !all_tracks.is_empty();
    let action_label = if has_tracks {
        state.t("随心播", "Shuffle")
    } else {
        state.t("扫描", "Scan")
    };
    let act_lbl_w = ui
        .painter()
        .layout_no_wrap(action_label.to_string(), font_bold(12.5), p_fg)
        .size()
        .x;
    let act_w = (act_lbl_w + 38.0).clamp(74.0, 106.0);
    let act_slot = Rect::from_center_size(
        pos2(draw_rect.right() - 16.0 - act_w * 0.5, avatar_c.y),
        vec2(act_w, 36.0),
    );
    let act_resp = ui.interact(act_slot, Id::unique("mine_hero_action"), Sense::click());
    let act_sc = animate_spring(
        &ctx,
        Id::unique("mine_hero_action_sc"),
        if act_resp.is_pointer_button_down_on() {
            0.91
        } else {
            1.0
        },
        SpringSpec::FAST_SPATIAL,
    );
    let act_draw = Rect::from_center_size(act_slot.center(), act_slot.size() * act_sc);
    ui.painter().rect_filled(
        act_draw,
        CornerRadius::same(18),
        fade_c(theme.primary_container, a),
    );
    let icon_sz = 14.5 * act_sc;
    let icon_gap = 5.0 * act_sc;
    let group_w = icon_sz + icon_gap + act_lbl_w;
    let group_left = act_draw.center().x - group_w * 0.5;
    let act_icon_c = pos2(group_left + icon_sz * 0.5, act_draw.center().y);
    if has_tracks {
        paint_icon(
            ui.painter(),
            act_icon_c,
            icon_sz,
            Icon::Shuffle,
            fade_c(theme.on_primary_container, a),
        );
    } else {
        paint_icon_rotated(
            ui.painter(),
            act_icon_c,
            icon_sz,
            Icon::Refresh,
            scan_spin,
            fade_c(theme.on_primary_container, a),
        );
    }
    paint_bold_text(
        ui.painter(),
        pos2(group_left + icon_sz + icon_gap, act_draw.center().y),
        Align2::LEFT_CENTER,
        action_label,
        12.5,
        fade_c(theme.on_primary_container, a),
    );
    if act_resp.clicked() {
        if has_tracks {
            state.play_all_shuffled(all_tracks.to_vec());
        } else if state.platform.has_permission(PermissionKind::Audio) {
            state.trigger_local_scan();
        } else {
            state.platform.request_permission(PermissionKind::Audio);
        }
    }

    // Middle name + status pills
    let text_x = avatar_c.x + 36.0;
    let text_max_w = (act_slot.left() - text_x - 10.0).max(70.0);
    let name_str = truncate_to_width(ui.painter(), &display_name, font_bold(18.0), text_max_w);
    paint_bold_text(
        ui.painter(),
        pos2(text_x, avatar_c.y - 10.0),
        Align2::LEFT_CENTER,
        &name_str,
        18.0,
        fade_c(theme.on_surface, a),
    );

    let mut sub_x = text_x;
    if is_vip {
        let vip_r = Rect::from_min_size(pos2(sub_x, avatar_c.y + 3.0), vec2(32.0, 17.0));
        ui.painter().rect_filled(
            vip_r,
            CornerRadius::same(8),
            fade_c(p_bg, a),
        );
        paint_bold_text(
            ui.painter(),
            vip_r.center(),
            Align2::CENTER_CENTER,
            "VIP",
            9.5,
            fade_c(p_fg, a),
        );
        sub_x = vip_r.right() + 6.0;
    }
    let sub_max_w = (act_slot.left() - sub_x - 10.0).max(40.0);
    let badge_str = truncate_to_width(ui.painter(), status_badge, font_regular(12.2), sub_max_w);
    ui.painter().text(
        pos2(sub_x, avatar_c.y + 11.5),
        Align2::LEFT_CENTER,
        badge_str,
        font_regular(12.2),
        fade_c(theme.on_surface_variant, a),
    );

    // Bottom 3-column sculpted library metric strip
    let strip_pad_x = 14.0;
    let strip_gap = 8.0;
    let strip_w = (draw_rect.width() - strip_pad_x * 2.0 - strip_gap * 2.0) / 3.0;
    let strip_h = 56.0;
    let strip_top = draw_rect.bottom() - strip_h - 14.0;
    let metric_bg = if theme.dark {
        theme.surface_container
    } else {
        theme.surface_container_lowest
    };

    let metrics = [
        (
            "mine_m_tracks",
            all_tracks.len(),
            state.t("曲库", "Tracks"),
            Some(Route::LocalMusic),
            Icon::MusicNote,
            theme.primary_container,
            theme.on_primary_container,
        ),
        (
            "mine_m_fav",
            fav_count,
            state.t("喜欢", "Liked"),
            Some(Route::Favorites),
            Icon::HeartFilled,
            theme.secondary_container,
            theme.on_secondary_container,
        ),
        (
            "mine_m_pl",
            total_playlists,
            state.t("歌单", "Playlists"),
            None,
            Icon::Queue,
            theme.tertiary_container,
            theme.on_tertiary_container,
        ),
    ];

    for (idx, (key, count, label, nav_route, icon, badge_bg, badge_fg)) in
        metrics.into_iter().enumerate()
    {
        let mx = draw_rect.left() + strip_pad_x + idx as f32 * (strip_w + strip_gap);
        let m_slot = Rect::from_min_size(pos2(mx, strip_top), vec2(strip_w, strip_h));
        let m_resp = ui.interact(m_slot, Id::unique(key), Sense::click());
        let m_sc = animate_spring(
            &ctx,
            Id::unique((key, "sc")),
            if m_resp.is_pointer_button_down_on() {
                0.94
            } else {
                1.0
            },
            SpringSpec::FAST_SPATIAL,
        );
        let m_draw = Rect::from_center_size(m_slot.center(), m_slot.size() * m_sc);
        if hidden_key != Some(key) {
            ui.painter().rect_filled(
                m_draw,
                CornerRadius::same(18),
                fade_c(metric_bg, a),
            );
            let anim_n = animate_spring(
                &ctx,
                Id::unique((key, "cnt")),
                count as f32,
                SpringSpec::EFFECTS,
            )
            .round()
            .max(0.0) as usize;
            paint_bold_text(
                ui.painter(),
                pos2(m_draw.center().x, m_draw.center().y - 8.5),
                Align2::CENTER_CENTER,
                &anim_n.to_string(),
                19.0,
                fade_c(theme.on_surface, a),
            );
            ui.painter().text(
                pos2(m_draw.center().x, m_draw.center().y + 12.0),
                Align2::CENTER_CENTER,
                label,
                font_regular(11.4),
                fade_c(theme.on_surface_variant, a),
            );
        }

        if m_resp.clicked() {
            if let Some(route) = nav_route {
                state.navigate_from(
                    route,
                    SharedElementOrigin {
                        card_key: key.to_string(),
                        card_rect: m_slot,
                        launch_rect: m_draw,
                        corner_radius: 18.0,
                        container_fill: metric_bg,
                        artwork: None,
                        badge: Some(SharedBadgeHero {
                            center: m_slot.center(),
                            radius: 17.0,
                            shape: SharedBadgeShape::Circle,
                            icon,
                            bg: badge_bg,
                            fg: badge_fg,
                            title: label.to_string(),
                            title_pos: pos2(m_slot.left() + 14.0, m_slot.center().y),
                            title_size: 15.0,
                            title_color: theme.on_surface,
                        }),
                    },
                );
            } else if let Some(first_pl) = state.user_playlists.first().cloned() {
                state.navigate(Route::UserPlaylistDetail(first_pl.id));
            } else if !state.netease_playlists.is_empty() {
                state.navigate(Route::NeteaseHub);
            } else if !state.qq_playlists.is_empty() {
                state.navigate(Route::QqMusicLibrary);
            } else {
                state.new_playlist_name.clear();
                state.show_create_playlist_dialog = true;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_library_bento_grid(
    ui: &mut Ui,
    avail: f32,
    state: &mut BusicState,
    theme: &BusicTheme,
    fav_count: usize,
    recent_count: usize,
    folder_count: usize,
    source_count: usize,
    enter: f32,
    hidden_key: Option<&str>,
) {
    let ctx = ui.ctx().clone();
    let a = enter.clamp(0.0, 1.0);
    let dy = (1.0 - enter) * 26.0;
    let enter_sc = 0.92 + 0.08 * a;

    let gap = 10.0;
    let tile_w = (avail - gap) * 0.5;
    let tile_h = 94.0;
    let grid_h = tile_h * 2.0 + gap;
    let (grid_rect, _) = ui.allocate_exact_size(vec2(avail, grid_h), Sense::hover());

    if a <= 0.02 {
        return;
    }

    let cur_is_fav = state
        .playback
        .current_track
        .as_ref()
        .map(|t| state.is_track_favorited(t))
        .unwrap_or(false);

    let (s_bg, s_fg) = tonal_badge_pair(
        theme.secondary_container,
        theme.secondary,
        theme.on_secondary,
        theme.on_secondary_container,
    );
    let (t_bg, t_fg) = tonal_badge_pair(
        theme.tertiary_container,
        theme.tertiary,
        theme.on_tertiary,
        theme.on_tertiary_container,
    );
    let (p_bg, p_fg) = tonal_badge_pair(
        theme.primary_container,
        theme.primary,
        theme.on_primary,
        theme.on_primary_container,
    );
    let recent_bg = if theme.dark {
        theme.surface_container_high
    } else {
        theme.surface_container
    };

    let fav_badge_bg = if cur_is_fav { theme.heart } else { s_bg };
    let fav_badge_fg = if cur_is_fav { Color32::WHITE } else { s_fg };

    struct BentoSpec<'a> {
        col: usize,
        row: usize,
        key: &'a str,
        title: &'a str,
        count: usize,
        icon: Icon,
        shape: SharedBadgeShape,
        container_bg: Color32,
        container_fg: Color32,
        badge_bg: Color32,
        badge_fg: Color32,
        route: Route,
    }

    let tiles = [
        BentoSpec {
            col: 0,
            row: 0,
            key: "mine_fav",
            title: state.t("我喜欢", "Favorites"),
            count: fav_count,
            icon: Icon::HeartFilled,
            shape: SharedBadgeShape::Squircle,
            container_bg: theme.secondary_container,
            container_fg: theme.on_secondary_container,
            badge_bg: fav_badge_bg,
            badge_fg: fav_badge_fg,
            route: Route::Favorites,
        },
        BentoSpec {
            col: 1,
            row: 0,
            key: "mine_recent",
            title: state.t("最近播放", "Recent"),
            count: recent_count,
            icon: Icon::Clock,
            shape: SharedBadgeShape::Circle,
            container_bg: recent_bg,
            container_fg: theme.on_surface,
            badge_bg: theme.primary_container,
            badge_fg: theme.on_primary_container,
            route: Route::Recent,
        },
        BentoSpec {
            col: 0,
            row: 1,
            key: "mine_folders",
            title: state.t("本地文件夹", "Folders"),
            count: folder_count,
            icon: Icon::Folder,
            shape: SharedBadgeShape::Squircle,
            container_bg: theme.tertiary_container,
            container_fg: theme.on_tertiary_container,
            badge_bg: t_bg,
            badge_fg: t_fg,
            route: Route::LocalFolders,
        },
        BentoSpec {
            col: 1,
            row: 1,
            key: "mine_sources",
            title: state.t("扩展音源", "Sources"),
            count: source_count,
            icon: Icon::Cloud,
            shape: SharedBadgeShape::Circle,
            container_bg: theme.primary_container,
            container_fg: theme.on_primary_container,
            badge_bg: p_bg,
            badge_fg: p_fg,
            route: Route::OnlineSources,
        },
    ];

    for spec in tiles {
        let tx = grid_rect.left() + spec.col as f32 * (tile_w + gap);
        let ty = grid_rect.top() + spec.row as f32 * (tile_h + gap);
        let slot = Rect::from_min_size(pos2(tx, ty), vec2(tile_w, tile_h));
        let resp = ui.interact(slot, Id::unique(spec.key), Sense::click());

        let press_sc = animate_spring(
            &ctx,
            Id::unique((spec.key, "sc")),
            if resp.is_pointer_button_down_on() {
                0.955
            } else {
                1.0
            },
            SpringSpec::FAST_SPATIAL,
        );
        let corner_r = animate_spring(
            &ctx,
            Id::unique((spec.key, "cr")),
            if resp.is_pointer_button_down_on() {
                20.0
            } else {
                26.0
            },
            SpringSpec::FAST_SPATIAL,
        )
        .round()
        .clamp(16.0, 32.0) as u8;

        let draw = Rect::from_center_size(
            slot.center() + vec2(0.0, dy),
            slot.size() * (press_sc * enter_sc),
        );
        let ns_a = a * state.non_shared_card_alpha(spec.key, &ctx);

        if hidden_key != Some(spec.key) {
            ui.painter().rect_filled(
                draw,
                CornerRadius::same(corner_r),
                fade_c(spec.container_bg, a),
            );

            let badge_c = pos2(draw.left() + 28.0, draw.top() + 28.0);
            match spec.shape {
                SharedBadgeShape::Squircle => {
                    ui.painter().rect_filled(
                        Rect::from_center_size(badge_c, vec2(34.0, 34.0)),
                        CornerRadius::same(12),
                        fade_c(spec.badge_bg, a),
                    );
                }
                SharedBadgeShape::Circle => {
                    ui.painter()
                        .circle_filled(badge_c, 17.0, fade_c(spec.badge_bg, a));
                }
                SharedBadgeShape::Scallop8 => {
                    paint_scallop(
                        ui.painter(),
                        badge_c,
                        18.0,
                        15.2,
                        8,
                        0.0,
                        fade_c(spec.badge_bg, a),
                    );
                }
                SharedBadgeShape::Cookie4 => {
                    paint_scallop(
                        ui.painter(),
                        badge_c,
                        18.0,
                        15.2,
                        4,
                        0.39,
                        fade_c(spec.badge_bg, a),
                    );
                }
            }
            paint_icon(
                ui.painter(),
                badge_c,
                16.2,
                spec.icon,
                fade_c(spec.badge_fg, a),
            );

            // Top-right expressive count numeral (non-shared -> fades in cleanly upon landing)
            if ns_a > 0.02 {
                paint_bold_text(
                    ui.painter(),
                    pos2(draw.right() - 16.0, draw.top() + 28.0),
                    Align2::RIGHT_CENTER,
                    &spec.count.to_string(),
                    19.0,
                    spec.container_fg.gamma_multiply(0.58 * ns_a),
                );
            }

            // Bottom-left shared bold title
            let tw = (draw.width() - 30.0).max(48.0);
            let t_str = truncate_to_width(ui.painter(), spec.title, font_bold(15.5), tw);
            paint_bold_text(
                ui.painter(),
                pos2(draw.left() + 16.0, draw.bottom() - 21.0),
                Align2::LEFT_CENTER,
                &t_str,
                15.5,
                fade_c(spec.container_fg, a),
            );
        }

        if resp.clicked() {
            state.navigate_from(
                spec.route,
                SharedElementOrigin {
                    card_key: spec.key.to_string(),
                    card_rect: slot,
                    launch_rect: draw,
                    corner_radius: 26.0,
                    container_fill: spec.container_bg,
                    artwork: None,
                    badge: Some(SharedBadgeHero {
                        center: pos2(slot.left() + 28.0, slot.top() + 28.0),
                        radius: 17.0,
                        shape: spec.shape,
                        icon: spec.icon,
                        bg: spec.badge_bg,
                        fg: spec.badge_fg,
                        title: spec.title.to_string(),
                        title_pos: pos2(slot.left() + 16.0, slot.bottom() - 21.0),
                        title_size: 15.5,
                        title_color: spec.container_fg,
                    }),
                },
            );
        }
    }
}

fn render_cloud_accounts_section(
    ui: &mut Ui,
    avail: f32,
    state: &mut BusicState,
    theme: &BusicTheme,
    enter: f32,
) {
    let a = enter.clamp(0.0, 1.0);
    if a <= 0.02 {
        return;
    }

    let any_signed_in = state.netease_account.is_some() || state.qq_session.is_some();
    ui.scope(|ui| {
        ui.multiply_opacity(a);
        let refresh_lbl = if any_signed_in {
            Some(if state.netease_loading || state.qq_loading {
                state.t("同步中…", "Syncing…")
            } else {
                state.t("刷新", "Refresh")
            })
        } else {
            None
        };
        if section_header(ui, state.t("云端服务", "Cloud Services"), refresh_lbl, theme) {
            if state.netease_account.is_some() {
                state.refresh_netease_account();
            }
            if state.qq_session.is_some() {
                state.refresh_qq_playlists();
            }
        }
    });
    ui.add_space(4.0);

    let prev_gap = ui.spacing().item_spacing.y;
    ui.spacing_mut().item_spacing.y = 3.0;

    // Account Row 1 (NetEase)
    {
        let is_signed = state.netease_account.is_some();
        let (title, subtitle, avatar_url, vip) = if let Some(acc) = &state.netease_account {
            let vip_prefix = if acc.vip_type > 0 { "VIP · " } else { "" };
            (
                acc.nickname.clone(),
                format!(
                    "{vip_prefix}{} {}",
                    state.netease_playlists.len(),
                    state.t("个歌单", "playlists")
                ),
                acc.avatar_url.clone(),
                acc.vip_type > 0,
            )
        } else {
            (
                state.t("网易云音乐", "NetEase Cloud Music").to_string(),
                state
                    .t("同步歌单、每日推荐与高品音源", "Sync playlists & lossless audio")
                    .to_string(),
                None,
                false,
            )
        };
        let clicked = render_cloud_account_row(
            ui,
            avail,
            "mine_acc_ncm",
            0,
            2,
            &title,
            &subtitle,
            avatar_url.as_deref(),
            is_signed,
            vip,
            if is_signed {
                state.t("曲库", "Open")
            } else {
                state.t("登录", "Sign In")
            },
            SharedBadgeShape::Cookie4,
            Icon::Cloud,
            theme.primary_container,
            theme.on_primary_container,
            a,
            theme,
            &mut state.artwork,
        );
        if clicked {
            if is_signed {
                state.navigate(Route::NeteaseHub);
            } else {
                state.show_netease_login_dialog = true;
                state.start_netease_qr_login();
            }
        }
    }

    // Account Row 2 (QQ Music)
    {
        let is_signed = state.qq_session.is_some();
        let (title, subtitle, avatar_url) = if let Some(sess) = &state.qq_session {
            (
                sess.account.nickname.clone(),
                format!(
                    "{} {}",
                    state.qq_playlists.len(),
                    state.t("个歌单", "playlists")
                ),
                sess.account.avatar_url.clone(),
            )
        } else {
            (
                state.t("QQ 音乐", "QQ Music").to_string(),
                state
                    .t("扫码同步我喜欢与自建歌单", "QR sign-in for favorites & playlists")
                    .to_string(),
                None,
            )
        };
        let clicked = render_cloud_account_row(
            ui,
            avail,
            "mine_acc_qq",
            1,
            2,
            &title,
            &subtitle,
            avatar_url.as_deref(),
            is_signed,
            false,
            if is_signed {
                state.t("曲库", "Library")
            } else {
                state.t("登录", "Sign In")
            },
            SharedBadgeShape::Scallop8,
            Icon::Disc,
            theme.tertiary_container,
            theme.on_tertiary_container,
            a,
            theme,
            &mut state.artwork,
        );
        if clicked {
            if is_signed {
                state.navigate(Route::QqMusicLibrary);
            } else {
                state.show_qq_account_dialog = true;
                let method = state.qq_login_ui.method;
                state.start_qq_qr_login(method);
            }
        }
    }

    ui.spacing_mut().item_spacing.y = prev_gap;
}

#[allow(clippy::too_many_arguments)]
fn render_cloud_account_row(
    ui: &mut Ui,
    avail: f32,
    id_key: &str,
    idx: usize,
    total: usize,
    title: &str,
    subtitle: &str,
    avatar_url: Option<&str>,
    is_signed: bool,
    is_vip: bool,
    action_text: &str,
    shape: SharedBadgeShape,
    icon: Icon,
    emblem_bg: Color32,
    emblem_fg: Color32,
    alpha: f32,
    theme: &BusicTheme,
    artwork: &mut crate::artwork::ArtworkCache,
) -> bool {
    let ctx = ui.ctx().clone();
    let (slot, resp) = ui.allocate_exact_size(vec2(avail, 74.0), Sense::click());
    let sc = animate_spring(
        &ctx,
        Id::unique((id_key, "sc")),
        if resp.is_pointer_button_down_on() {
            0.978
        } else {
            1.0
        },
        SpringSpec::FAST_SPATIAL,
    );
    let draw = Rect::from_center_size(slot.center(), slot.size() * sc);
    let radius = segmented_item_radius(idx, total, 24, 6);
    let row_bg = if resp.is_pointer_button_down_on() {
        theme.surface_container_high
    } else if resp.hovered() {
        theme.surface_container
    } else {
        theme.surface_container_low
    };
    ui.painter()
        .rect_filled(draw, radius, fade_c(row_bg, alpha));

    // Left avatar or geometric emblem
    let icon_c = pos2(draw.left() + 37.0, draw.center().y);
    if is_signed && avatar_url.is_some_and(|s| !s.trim().is_empty()) {
        let av_r = Rect::from_center_size(icon_c, vec2(44.0, 44.0));
        paint_artwork_rect_parallax(
            ui,
            av_r,
            22.0,
            0.0,
            alpha,
            avatar_url,
            None,
            None,
            palette_for_seed(title),
            artwork,
        );
        let dot_c = pos2(icon_c.x + 16.0, icon_c.y + 16.0);
        ui.painter()
            .circle_filled(dot_c, 5.5, fade_c(row_bg, alpha));
        ui.painter()
            .circle_filled(dot_c, 3.6, fade_c(theme.local_green, alpha));
    } else {
        match shape {
            SharedBadgeShape::Cookie4 => {
                paint_scallop(
                    ui.painter(),
                    icon_c,
                    22.5,
                    19.2,
                    4,
                    0.39,
                    fade_c(emblem_bg, alpha),
                );
            }
            SharedBadgeShape::Scallop8 => {
                paint_scallop(
                    ui.painter(),
                    icon_c,
                    22.5,
                    19.4,
                    8,
                    0.0,
                    fade_c(emblem_bg, alpha),
                );
            }
            _ => {
                ui.painter()
                    .circle_filled(icon_c, 22.0, fade_c(emblem_bg, alpha));
            }
        }
        paint_icon(ui.painter(), icon_c, 19.5, icon, fade_c(emblem_fg, alpha));
    }

    // Right action pill
    let lbl_w = ui
        .painter()
        .layout_no_wrap(action_text.to_string(), font_bold(12.5), theme.on_surface)
        .size()
        .x;
    let pill_w = (lbl_w + 26.0).clamp(58.0, 86.0);
    let pill_r = Rect::from_center_size(
        pos2(draw.right() - 14.0 - pill_w * 0.5, draw.center().y),
        vec2(pill_w, 32.0),
    );
    let (p_fill, p_text) = if is_signed {
        (emblem_bg, emblem_fg)
    } else if idx == 0 {
        (theme.primary, theme.on_primary)
    } else {
        (theme.secondary_container, theme.on_secondary_container)
    };
    ui.painter()
        .rect_filled(pill_r, CornerRadius::same(16), fade_c(p_fill, alpha));
    paint_bold_text(
        ui.painter(),
        pill_r.center(),
        Align2::CENTER_CENTER,
        action_text,
        12.5,
        fade_c(p_text, alpha),
    );

    // Center title + subtitle (strictly truncated against right pill)
    let text_x = icon_c.x + 33.0;
    let max_w = (pill_r.left() - text_x - 10.0).max(64.0);
    let t_str = truncate_to_width(ui.painter(), title, font_bold(15.5), max_w);
    paint_bold_text(
        ui.painter(),
        pos2(text_x, draw.center().y - 9.5),
        Align2::LEFT_CENTER,
        &t_str,
        15.5,
        fade_c(theme.on_surface, alpha),
    );
    let sub_color = if is_vip {
        theme.primary
    } else {
        theme.on_surface_variant
    };
    let s_str = truncate_to_width(ui.painter(), subtitle, font_regular(12.0), max_w);
    ui.painter().text(
        pos2(text_x, draw.center().y + 10.5),
        Align2::LEFT_CENTER,
        s_str,
        font_regular(12.0),
        fade_c(sub_color, alpha),
    );

    resp.clicked()
}

fn render_user_playlists_section(
    ui: &mut Ui,
    avail: f32,
    state: &mut BusicState,
    theme: &BusicTheme,
    enter: f32,
    hidden_key: Option<&str>,
) {
    let ctx = ui.ctx().clone();
    let a = enter.clamp(0.0, 1.0);
    if a <= 0.02 {
        return;
    }

    ui.scope(|ui| {
        ui.multiply_opacity(a);
        if section_header(
            ui,
            state.t("自建歌单", "My Playlists"),
            Some(state.t("+ 新建", "+ New")),
            theme,
        ) {
            state.new_playlist_name.clear();
            state.show_create_playlist_dialog = true;
        }
    });
    ui.add_space(4.0);

    if state.user_playlists.is_empty() {
        let (slot, resp) = ui.allocate_exact_size(vec2(avail, 76.0), Sense::click());
        let sc = animate_spring(
            &ctx,
            Id::unique("mine_empty_pl_sc"),
            if resp.is_pointer_button_down_on() {
                0.975
            } else {
                1.0
            },
            SpringSpec::FAST_SPATIAL,
        );
        let draw = Rect::from_center_size(slot.center(), slot.size() * sc);
        let bg = if resp.is_pointer_button_down_on() {
            theme.surface_container_high
        } else {
            theme.surface_container_low
        };
        ui.painter()
            .rect_filled(draw, CornerRadius::same(24), fade_c(bg, a));

        let badge_c = pos2(draw.left() + 38.0, draw.center().y);
        ui.painter().rect_filled(
            Rect::from_center_size(badge_c, vec2(44.0, 44.0)),
            CornerRadius::same(15),
            fade_c(theme.primary_container, a),
        );
        paint_icon(
            ui.painter(),
            badge_c,
            20.0,
            Icon::Plus,
            fade_c(theme.on_primary_container, a),
        );

        let text_x = badge_c.x + 34.0;
        let max_w = (draw.right() - text_x - 36.0).max(80.0);
        let t_str = truncate_to_width(
            ui.painter(),
            state.t("创建你的第一个歌单", "Create your first playlist"),
            font_bold(15.0),
            max_w,
        );
        paint_bold_text(
            ui.painter(),
            pos2(text_x, draw.center().y - 9.0),
            Align2::LEFT_CENTER,
            &t_str,
            15.0,
            fade_c(theme.on_surface, a),
        );
        let s_str = truncate_to_width(
            ui.painter(),
            state.t("轻点此处自由整理本地与云端歌曲", "Tap here to curate local & cloud tracks"),
            font_regular(12.0),
            max_w,
        );
        ui.painter().text(
            pos2(text_x, draw.center().y + 10.5),
            Align2::LEFT_CENTER,
            s_str,
            font_regular(12.0),
            fade_c(theme.on_surface_variant, a),
        );
        paint_icon(
            ui.painter(),
            pos2(draw.right() - 20.0, draw.center().y),
            14.5,
            Icon::ChevronRight,
            fade_c(theme.on_surface_variant, a),
        );

        if resp.clicked() {
            state.new_playlist_name.clear();
            state.show_create_playlist_dialog = true;
        }
        return;
    }

    let pls = state.user_playlists.clone();
    let len = pls.len();
    let prev_gap = ui.spacing().item_spacing.y;
    ui.spacing_mut().item_spacing.y = 3.0;

    for (idx, pl) in pls.iter().enumerate() {
        let card_key = format!("mine_user_pl_{}", pl.id);
        let tracks: Vec<AudioTrack> = pl
            .track_ids
            .iter()
            .filter_map(|id| state.find_track_by_id(id))
            .collect();
        let has_tracks = !tracks.is_empty();

        let (slot, resp) = ui.allocate_exact_size(vec2(avail, 68.0), Sense::click());
        let play_c = pos2(slot.right() - 52.0, slot.center().y);
        let play_slot = Rect::from_center_size(play_c, vec2(36.0, 36.0));
        let play_resp = if has_tracks {
            Some(ui.interact(
                play_slot,
                Id::unique(("mine_user_pl_play", &pl.id)),
                Sense::click(),
            ))
        } else {
            None
        };
        let play_down = play_resp
            .as_ref()
            .is_some_and(|r| r.is_pointer_button_down_on());

        let sc = animate_spring(
            &ctx,
            Id::unique(("mine_user_pl_sc", &pl.id)),
            if resp.is_pointer_button_down_on() && !play_down {
                0.98
            } else {
                1.0
            },
            SpringSpec::FAST_SPATIAL,
        );
        let draw = Rect::from_center_size(slot.center(), slot.size() * sc);
        let ns_a = a * state.non_shared_card_alpha(&card_key, &ctx);

        let cover_rect = Rect::from_center_size(
            pos2(draw.left() + 34.0, draw.center().y),
            vec2(46.0, 46.0),
        );
        let rest_cover = Rect::from_center_size(
            pos2(slot.left() + 34.0, slot.center().y),
            vec2(46.0, 46.0),
        );

        if hidden_key != Some(card_key.as_str()) {
            let bg = if resp.is_pointer_button_down_on() && !play_down {
                theme.surface_container_high
            } else if resp.hovered() {
                theme.surface_container
            } else {
                theme.surface_container_low
            };
            ui.painter().rect_filled(
                draw,
                segmented_item_radius(idx, len, 22, 6),
                fade_c(bg, a),
            );

            // Dynamic playlist cover: 2x2 mosaic (>= 4 tracks), single cover (1..3 tracks), or Queue squircle
            if tracks.len() >= 4 {
                paint_playlist_mosaic(ui, cover_rect, &tracks[..4], a, theme, &mut state.artwork);
            } else if let Some(first) = tracks.first() {
                paint_artwork_rect_parallax(
                    ui,
                    cover_rect,
                    14.0,
                    0.0,
                    a,
                    first.album_art_uri.as_deref(),
                    Some(first.uri.as_str()),
                    first.file_path.as_deref(),
                    first.palette(),
                    &mut state.artwork,
                );
            } else {
                ui.painter().rect_filled(
                    cover_rect,
                    CornerRadius::same(14),
                    fade_c(theme.primary_container, a),
                );
                paint_icon(
                    ui.painter(),
                    cover_rect.center(),
                    19.0,
                    Icon::Queue,
                    fade_c(theme.on_primary_container, a),
                );
            }

            let right_reserve = if has_tracks { 82.0 } else { 36.0 };
            let text_x = cover_rect.right() + 12.0;
            let text_w = (draw.right() - text_x - right_reserve).max(60.0);
            let name_str = truncate_to_width(ui.painter(), &pl.name, font_bold(15.0), text_w);
            paint_bold_text(
                ui.painter(),
                pos2(text_x, draw.center().y - 9.0),
                Align2::LEFT_CENTER,
                &name_str,
                15.0,
                fade_c(theme.on_surface, a),
            );

            if ns_a > 0.02 {
                ui.painter().text(
                    pos2(text_x, draw.center().y + 10.5),
                    Align2::LEFT_CENTER,
                    format!(
                        "{} {}",
                        pl.track_ids.len(),
                        state.t("首歌曲", "tracks")
                    ),
                    font_regular(12.0),
                    fade_c(theme.on_surface_variant, ns_a),
                );

                if has_tracks {
                    let p_sc = animate_spring(
                        &ctx,
                        Id::unique(("mine_user_pl_play_sc", &pl.id)),
                        if play_down { 0.86 } else { 1.0 },
                        SpringSpec::FAST_SPATIAL,
                    );
                    let pc = pos2(draw.right() - 52.0, draw.center().y);
                    ui.painter().circle_filled(
                        pc,
                        16.5 * p_sc,
                        fade_c(theme.primary_container, ns_a),
                    );
                    paint_icon(
                        ui.painter(),
                        pc,
                        13.0 * p_sc,
                        Icon::Play,
                        fade_c(theme.on_primary_container, ns_a),
                    );
                }

                paint_icon(
                    ui.painter(),
                    pos2(draw.right() - 18.0, draw.center().y),
                    14.0,
                    Icon::ChevronRight,
                    fade_c(theme.on_surface_variant, ns_a),
                );
            }
        }

        if play_resp.is_some_and(|r| r.clicked()) {
            if let Some(first) = tracks.first().cloned() {
                state.play_track(first, tracks);
            }
        } else if resp.clicked() {
            let first_art = tracks.first().map(|t| SharedArtworkHero {
                rect: rest_cover,
                launch_rect: cover_rect,
                radius: 14.0,
                cover_url: t.album_art_uri.clone(),
                track_uri: Some(t.uri.clone()),
                file_path: t.file_path.clone(),
                palette: t.palette(),
            });
            state.navigate_from(
                Route::UserPlaylistDetail(pl.id.clone()),
                SharedElementOrigin {
                    card_key,
                    card_rect: slot,
                    launch_rect: draw,
                    corner_radius: 20.0,
                    container_fill: theme.surface_container_low,
                    artwork: first_art,
                    badge: tracks.is_empty().then(|| SharedBadgeHero {
                        center: rest_cover.center(),
                        radius: 21.0,
                        shape: SharedBadgeShape::Squircle,
                        icon: Icon::Queue,
                        bg: theme.primary_container,
                        fg: theme.on_primary_container,
                        title: pl.name.clone(),
                        title_pos: pos2(rest_cover.right() + 12.0, slot.center().y - 9.0),
                        title_size: 15.0,
                        title_color: theme.on_surface,
                    }),
                },
            );
        }
    }

    ui.spacing_mut().item_spacing.y = prev_gap;
}

fn paint_playlist_mosaic(
    ui: &mut Ui,
    rect: Rect,
    tracks: &[AudioTrack],
    alpha: f32,
    theme: &BusicTheme,
    artwork: &mut crate::artwork::ArtworkCache,
) {
    ui.painter().rect_filled(
        rect,
        CornerRadius::same(13),
        fade_c(theme.surface_container_high, alpha),
    );
    let pad = 2.0;
    let gap = 1.5;
    let cell = (rect.width() - pad * 2.0 - gap) * 0.5;
    for (i, trk) in tracks.iter().take(4).enumerate() {
        let col = (i % 2) as f32;
        let row = (i / 2) as f32;
        let cell_r = Rect::from_min_size(
            pos2(
                rect.left() + pad + col * (cell + gap),
                rect.top() + pad + row * (cell + gap),
            ),
            vec2(cell, cell),
        );
        paint_artwork_rect_parallax(
            ui,
            cell_r,
            5.0,
            0.0,
            alpha,
            trk.album_art_uri.as_deref(),
            Some(trk.uri.as_str()),
            trk.file_path.as_deref(),
            trk.palette(),
            artwork,
        );
    }
}

fn render_cloud_playlists_section(
    ui: &mut Ui,
    avail: f32,
    state: &mut BusicState,
    theme: &BusicTheme,
    enter: f32,
    hidden_key: Option<&str>,
) {
    let ctx = ui.ctx().clone();
    let a = enter.clamp(0.0, 1.0);
    if a <= 0.02 {
        return;
    }

    let has_ncm = !state.netease_playlists.is_empty();
    let has_qq = !state.qq_playlists.is_empty();
    let filter_id = Id::unique("mine_cloud_pl_filter");
    let mut active_filter = ctx.data(|d| {
        d.get_temp::<CloudPlaylistFilter>(filter_id).unwrap_or(if has_ncm {
            CloudPlaylistFilter::Netease
        } else {
            CloudPlaylistFilter::Qq
        })
    });
    if active_filter == CloudPlaylistFilter::Netease && !has_ncm && has_qq {
        active_filter = CloudPlaylistFilter::Qq;
    } else if active_filter == CloudPlaylistFilter::Qq && !has_qq && has_ncm {
        active_filter = CloudPlaylistFilter::Netease;
    }

    ui.scope(|ui| {
        ui.multiply_opacity(a);
        if section_header(
            ui,
            state.t("云端歌单", "Cloud Playlists"),
            Some(state.t("全部", "See All")),
            theme,
        ) {
            match active_filter {
                CloudPlaylistFilter::Netease => state.navigate(Route::NeteaseHub),
                CloudPlaylistFilter::Qq => state.navigate(Route::QqMusicLibrary),
            }
        }
    });

    // Source selector pills only when BOTH cloud libraries have playlists
    if has_ncm && has_qq {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let tabs = [
                (
                    CloudPlaylistFilter::Netease,
                    format!("{} ({})", state.t("网易云", "NetEase"), state.netease_playlists.len()),
                ),
                (
                    CloudPlaylistFilter::Qq,
                    format!("{} ({})", state.t("QQ 音乐", "QQ Music"), state.qq_playlists.len()),
                ),
            ];
            for (kind, label) in tabs {
                let selected = active_filter == kind;
                let w = ui
                    .painter()
                    .layout_no_wrap(label.clone(), font_medium(12.5), theme.on_surface)
                    .size()
                    .x
                    + 26.0;
                let (r, resp) = ui.allocate_exact_size(vec2(w, 32.0), Sense::click());
                let sc = animate_spring(
                    &ctx,
                    Id::unique(("mine_cpl_tab", kind as u8)),
                    if resp.is_pointer_button_down_on() {
                        0.93
                    } else {
                        1.0
                    },
                    SpringSpec::FAST_SPATIAL,
                );
                let draw = Rect::from_center_size(r.center(), r.size() * sc);
                let (bg, fg) = if selected {
                    (theme.primary_container, theme.on_primary_container)
                } else {
                    (theme.surface_container_high, theme.on_surface_variant)
                };
                ui.painter()
                    .rect_filled(draw, CornerRadius::same(16), fade_c(bg, a));
                paint_medium_text(
                    ui.painter(),
                    draw.center(),
                    Align2::CENTER_CENTER,
                    &label,
                    12.5,
                    fade_c(fg, a),
                );
                if resp.clicked() {
                    active_filter = kind;
                }
            }
        });
        ctx.data_mut(|d| d.insert_temp(filter_id, active_filter));
    }

    ui.add_space(4.0);

    let prev_gap = ui.spacing().item_spacing.y;
    ui.spacing_mut().item_spacing.y = 3.0;

    match active_filter {
        CloudPlaylistFilter::Netease => {
            let ncm_pls: Vec<_> = state.netease_playlists.iter().take(8).cloned().collect();
            let len = ncm_pls.len();
            for (idx, pl) in ncm_pls.iter().enumerate() {
                let card_key = format!("mine_ncm_pl_{}", pl.id);
                let (slot, resp) = ui.allocate_exact_size(vec2(avail, 68.0), Sense::click());
                let sc = animate_spring(
                    &ctx,
                    Id::unique(("mine_ncm_pl_sc", pl.id)),
                    if resp.is_pointer_button_down_on() {
                        0.98
                    } else {
                        1.0
                    },
                    SpringSpec::FAST_SPATIAL,
                );
                let draw = Rect::from_center_size(slot.center(), slot.size() * sc);
                let ns_a = a * state.non_shared_card_alpha(&card_key, &ctx);
                let cover = Rect::from_center_size(
                    pos2(draw.left() + 34.0, draw.center().y),
                    vec2(46.0, 46.0),
                );
                let rest_cover = Rect::from_center_size(
                    pos2(slot.left() + 34.0, slot.center().y),
                    vec2(46.0, 46.0),
                );

                if hidden_key != Some(card_key.as_str()) {
                    let bg = if resp.is_pointer_button_down_on() {
                        theme.surface_container_high
                    } else if resp.hovered() {
                        theme.surface_container
                    } else {
                        theme.surface_container_low
                    };
                    ui.painter().rect_filled(
                        draw,
                        segmented_item_radius(idx, len, 22, 6),
                        fade_c(bg, a),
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
                    let tw = (draw.width() - 96.0).max(60.0);
                    let t_str = truncate_to_width(ui.painter(), &pl.name, font_bold(15.0), tw);
                    paint_bold_text(
                        ui.painter(),
                        pos2(cover.right() + 12.0, draw.center().y - 9.0),
                        Align2::LEFT_CENTER,
                        &t_str,
                        15.0,
                        fade_c(theme.on_surface, a),
                    );
                    if ns_a > 0.02 {
                        let raw_sub = if pl.creator_name.trim().is_empty() {
                            format!("{} {}", pl.track_count, state.t("首歌曲", "tracks"))
                        } else {
                            format!(
                                "{} {} · {}",
                                pl.track_count,
                                state.t("首", "tracks"),
                                pl.creator_name
                            )
                        };
                        let s_str =
                            truncate_to_width(ui.painter(), &raw_sub, font_regular(12.0), tw);
                        ui.painter().text(
                            pos2(cover.right() + 12.0, draw.center().y + 10.5),
                            Align2::LEFT_CENTER,
                            s_str,
                            font_regular(12.0),
                            fade_c(theme.on_surface_variant, ns_a),
                        );
                        paint_icon(
                            ui.painter(),
                            pos2(draw.right() - 18.0, draw.center().y),
                            14.0,
                            Icon::ChevronRight,
                            fade_c(theme.on_surface_variant, ns_a),
                        );
                    }
                }

                if resp.clicked() {
                    state.load_netease_playlist_tracks(pl);
                    state.navigate_from(
                        Route::NeteasePlaylistDetail(pl.clone()),
                        SharedElementOrigin {
                            card_key,
                            card_rect: slot,
                            launch_rect: draw,
                            corner_radius: 20.0,
                            container_fill: theme.surface_container_low,
                            artwork: Some(SharedArtworkHero {
                                rect: rest_cover,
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
        }
        CloudPlaylistFilter::Qq => {
            let qq_pls: Vec<_> = state.qq_playlists.iter().take(8).cloned().collect();
            let len = qq_pls.len();
            for (idx, pl) in qq_pls.iter().enumerate() {
                let (slot, resp) = ui.allocate_exact_size(vec2(avail, 66.0), Sense::click());
                let sc = animate_spring(
                    &ctx,
                    Id::unique(("mine_qq_pl_sc", pl.directory_id)),
                    if resp.is_pointer_button_down_on() {
                        0.98
                    } else {
                        1.0
                    },
                    SpringSpec::FAST_SPATIAL,
                );
                let draw = Rect::from_center_size(slot.center(), slot.size() * sc);
                let bg = if resp.is_pointer_button_down_on() {
                    theme.surface_container_high
                } else if resp.hovered() {
                    theme.surface_container
                } else {
                    theme.surface_container_low
                };
                ui.painter().rect_filled(
                    draw,
                    segmented_item_radius(idx, len, 22, 6),
                    fade_c(bg, a),
                );

                let icon_r = Rect::from_center_size(
                    pos2(draw.left() + 34.0, draw.center().y),
                    vec2(44.0, 44.0),
                );
                let (ib_bg, ib_fg, icon) = if pl.is_liked() {
                    (theme.secondary_container, theme.heart, Icon::HeartFilled)
                } else {
                    (
                        theme.tertiary_container,
                        theme.on_tertiary_container,
                        Icon::Disc,
                    )
                };
                ui.painter()
                    .rect_filled(icon_r, CornerRadius::same(14), fade_c(ib_bg, a));
                paint_icon(ui.painter(), icon_r.center(), 19.0, icon, fade_c(ib_fg, a));

                let tw = (draw.width() - 96.0).max(60.0);
                let t_str = truncate_to_width(ui.painter(), &pl.name, font_bold(15.0), tw);
                paint_bold_text(
                    ui.painter(),
                    pos2(icon_r.right() + 12.0, draw.center().y - 9.0),
                    Align2::LEFT_CENTER,
                    &t_str,
                    15.0,
                    fade_c(theme.on_surface, a),
                );
                ui.painter().text(
                    pos2(icon_r.right() + 12.0, draw.center().y + 10.5),
                    Align2::LEFT_CENTER,
                    format!("{} {}", pl.count.max(0), state.t("首歌曲", "tracks")),
                    font_regular(12.0),
                    fade_c(theme.on_surface_variant, a),
                );
                paint_icon(
                    ui.painter(),
                    pos2(draw.right() - 18.0, draw.center().y),
                    14.0,
                    Icon::ChevronRight,
                    fade_c(theme.on_surface_variant, a),
                );

                if resp.clicked() {
                    state.qq_selected_dir_id = Some(pl.directory_id);
                    state.load_qq_playlist_tracks(pl.clone());
                    state.navigate(Route::QqMusicLibrary);
                }
            }
        }
    }

    ui.spacing_mut().item_spacing.y = prev_gap;
}
