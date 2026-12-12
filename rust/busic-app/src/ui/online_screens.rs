use busic_core::model::{
    NeteaseAlbumMeta, NeteasePlaylistMeta, QqMusicLoginMethod, palette_for_seed,
};
use busic_core::online::qqmusic;
use egui::{
    Align, Align2, Color32, CornerRadius, Layout, Margin, Rect, RichText, ScrollArea, Sense, Ui,
    pos2, vec2,
};

use crate::state::{
    BusicState, NeteaseLoginTab, Route, SharedArtworkHero, SharedElementOrigin, WorkerEvent,
};
use crate::ui::components::{
    apply_pending_android_ime_before_edit, bold_label, card_frame, connected_button_group,
    filled_pill_button, finalize_android_ime_after_edit, icon_button, m3e_text_field,
    modal_bottom_sheet, paint_artwork_rect, paint_medium_text, pill_button, queue_ime_sync_text,
    render_segmented_tracks, section_header, tonal_card_frame, top_bar, truncate_to_width,
};
use crate::ui::icons::{Icon, paint_icon, paint_icon_rotated};
use crate::ui::shapes::segmented_item_radius;
use crate::ui::theme::{BusicTheme, font_medium, font_regular};

pub fn show_netease_hub(ui: &mut Ui, state: &mut BusicState, theme: &BusicTheme) {
    let bottom_pad = state.insets.bottom + 106.0;
    egui::Frame::new()
        .inner_margin(Margin {
            left: 16,
            right: 16,
            top: (state.insets.top as i8).max(8),
            bottom: 0,
        })
        .show(ui, |ui| {
            let back = top_bar(
                ui,
                state.t("网易云音乐", "NetEase Cloud Music"),
                theme,
                true,
                |ui| {
                    if icon_button(
                        ui,
                        40.0,
                        Icon::Refresh,
                        17.0,
                        theme.surface_container_high,
                        theme.on_surface,
                    )
                    .clicked()
                    {
                        state.refresh_netease_account();
                        state.refresh_netease_home();
                    }
                },
            );
            if back {
                state.go_back();
            }

            ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(12.0);

                    tonal_card_frame(theme.primary_container, 26).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                if let Some(acc) = &state.netease_account {
                                    bold_label(ui, &acc.nickname, 19.0, theme.on_primary_container);
                                    ui.label(
                                        RichText::new(format!(
                                            "UID {} · {} {}",
                                            acc.user_id,
                                            state.netease_liked_ids.len(),
                                            state.t("首红心", "liked")
                                        ))
                                        .size(12.5)
                                        .color(theme.on_primary_container.gamma_multiply(0.8)),
                                    );
                                } else {
                                    bold_label(
                                        ui,
                                        state.t("未登录账号", "Not signed in"),
                                        16.0,
                                        theme.on_primary_container,
                                    );
                                }
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if state.netease_account.is_some() {
                                    if filled_pill_button(
                                        ui,
                                        state.t("退出登录", "Sign Out"),
                                        None,
                                        theme.surface_container_lowest,
                                        theme.on_surface,
                                    )
                                    .clicked()
                                    {
                                        state.logout_netease();
                                    }
                                } else if filled_pill_button(
                                    ui,
                                    state.t("去登录", "Sign In"),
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

                    ui.add_space(14.0);

                    if filled_pill_button(
                        ui,
                        state.t("查看每日推荐 (30首)", "Daily 30 Recommendations"),
                        Some(Icon::Sparkles),
                        theme.tertiary_container,
                        theme.on_tertiary_container,
                    )
                    .clicked()
                    {
                        state.navigate(Route::NeteaseDaily);
                    }

                    if !state.netease_playlists.is_empty() {
                        ui.add_space(18.0);
                        section_header(ui, state.t("我的歌单", "My Playlists"), None, theme);
                        ui.add_space(8.0);
                        let list = state.netease_playlists.clone();
                        render_netease_playlist_list(ui, &list, state, theme);
                    }

                    if !state.netease_recommend_playlists.is_empty() {
                        ui.add_space(20.0);
                        section_header(ui, state.t("推荐歌单", "Recommended"), None, theme);
                        ui.add_space(8.0);
                        let list = state.netease_recommend_playlists.clone();
                        render_netease_playlist_list(ui, &list, state, theme);
                    }

                    ui.add_space(bottom_pad);
                });
        });
}

fn render_netease_playlist_list(
    ui: &mut Ui,
    list: &[NeteasePlaylistMeta],
    state: &mut BusicState,
    theme: &BusicTheme,
) {
    let len = list.len();
    ui.spacing_mut().item_spacing.y = 3.0;
    for (idx, pl) in list.iter().enumerate() {
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 66.0), Sense::click());
        let bg = if resp.hovered() {
            theme.surface_container
        } else {
            theme.surface_container_low
        };
        ui.painter()
            .rect_filled(rect, segmented_item_radius(idx, len, 22, 6), bg);
        let cover =
            Rect::from_center_size(pos2(rect.left() + 33.0, rect.center().y), vec2(46.0, 46.0));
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
        let tw = (rect.width() - 96.0).max(60.0);
        let t_str = truncate_to_width(ui.painter(), &pl.name, font_medium(15.0), tw);
        paint_medium_text(
            ui.painter(),
            pos2(cover.right() + 12.0, rect.center().y - 9.5),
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
                    card_key: format!("hub_ncm_pl_{}", pl.id),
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

pub fn show_netease_daily(ui: &mut Ui, state: &mut BusicState, theme: &BusicTheme) {
    let bottom_pad = state.insets.bottom + 106.0;
    egui::Frame::new()
        .inner_margin(Margin {
            left: 16,
            right: 16,
            top: (state.insets.top as i8).max(8),
            bottom: 0,
        })
        .show(ui, |ui| {
            let back = top_bar(ui, state.t("每日推荐", "Daily 30"), theme, true, |ui| {
                if !state.netease_daily_tracks.is_empty()
                    && filled_pill_button(
                        ui,
                        state.t("播放全部", "Play All"),
                        Some(Icon::Play),
                        theme.primary,
                        theme.on_primary,
                    )
                    .clicked()
                {
                    let all = state.netease_daily_tracks.clone();
                    state.play_track(all[0].clone(), all);
                }
            });
            if back {
                state.go_back();
            }
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(12.0);
                    let tracks = state.netease_daily_tracks.clone();
                    if tracks.is_empty() {
                        card_frame(theme, 24).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                            RichText::new(state.t(
                                "请先登录网易云音乐账号以获取个性化每日推荐。",
                                "Sign in to NetEase Cloud Music for personalized Daily 30 tracks.",
                            ))
                            .color(theme.on_surface_variant),
                        );
                            ui.add_space(12.0);
                            if filled_pill_button(
                                ui,
                                state.t("登录账号", "Sign In"),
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
                    } else {
                        render_segmented_tracks(ui, &tracks, state, theme);
                    }
                    ui.add_space(bottom_pad);
                });
        });
}

fn render_async_track_state_card(
    ui: &mut Ui,
    is_loading: bool,
    error: Option<&str>,
    loading_text: &str,
    empty_text: &str,
    retry_label: &str,
    refresh_label: &str,
    failed_title: &str,
    theme: &BusicTheme,
) -> bool {
    let mut retry_clicked = false;
    card_frame(theme, 24).show(ui, |ui| {
        ui.set_width(ui.available_width());
        if is_loading {
            let t = ui.ctx().input(|i| i.time);
            ui.ctx().request_repaint();
            ui.horizontal(|ui| {
                let (icon_r, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
                paint_icon_rotated(
                    ui.painter(),
                    icon_r.center(),
                    16.0,
                    Icon::Refresh,
                    (t * 4.2) as f32,
                    theme.primary,
                );
                ui.add_space(6.0);
                ui.label(RichText::new(loading_text).color(theme.on_surface_variant));
            });
        } else if let Some(err) = error {
            bold_label(ui, failed_title, 15.0, theme.on_surface);
            ui.add_space(4.0);
            ui.label(
                RichText::new(err)
                    .size(12.5)
                    .color(theme.on_surface_variant),
            );
            ui.add_space(12.0);
            if filled_pill_button(
                ui,
                retry_label,
                Some(Icon::Refresh),
                theme.primary,
                theme.on_primary,
            )
            .clicked()
            {
                retry_clicked = true;
            }
        } else {
            ui.horizontal(|ui| {
                ui.label(RichText::new(empty_text).color(theme.on_surface_variant));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if filled_pill_button(
                        ui,
                        refresh_label,
                        Some(Icon::Refresh),
                        theme.secondary_container,
                        theme.on_secondary_container,
                    )
                    .clicked()
                    {
                        retry_clicked = true;
                    }
                });
            });
        }
    });
    retry_clicked
}

pub fn show_netease_playlist_detail(
    ui: &mut Ui,
    meta: &NeteasePlaylistMeta,
    state: &mut BusicState,
    theme: &BusicTheme,
) {
    let bottom_pad = state.insets.bottom + 106.0;
    let cached = state.netease_playlist_cache.contains_key(&meta.id);
    let mut is_loading = state.netease_playlist_loading.contains(&meta.id);
    let error = state.netease_playlist_errors.get(&meta.id).cloned();
    if !cached && !is_loading && error.is_none() {
        state.load_netease_playlist_tracks(meta);
        is_loading = true;
    }
    let tracks = state
        .netease_playlist_cache
        .get(&meta.id)
        .cloned()
        .unwrap_or_default();
    egui::Frame::new()
        .inner_margin(Margin {
            left: 16,
            right: 16,
            top: (state.insets.top as i8).max(8),
            bottom: 0,
        })
        .show(ui, |ui| {
            let back = top_bar(ui, state.t("歌单", "Playlist"), theme, true, |_| {});
            if back {
                state.go_back();
            }
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(12.0);

                    // MD3 Hero Header Card — serves as the exact shared-element landing target for covers
                    tonal_card_frame(theme.surface_container_low, 28).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let (art_r, _) =
                                ui.allocate_exact_size(vec2(104.0, 104.0), Sense::hover());
                            let cur_route = Route::NeteasePlaylistDetail(meta.clone());
                            let flying = state.report_shared_dest_artwork(&cur_route, art_r, 22.0);
                            if !flying {
                                paint_artwork_rect(
                                    ui,
                                    art_r,
                                    22.0,
                                    meta.cover_url.as_deref(),
                                    None,
                                    None,
                                    palette_for_seed(&meta.name),
                                    &mut state.artwork,
                                );
                            }
                            ui.add_space(12.0);
                            let info_w = (ui.available_width() - 4.0).max(120.0);
                            ui.vertical(|ui| {
                                ui.set_max_width(info_w);
                                bold_label(ui, &meta.name, 18.0, theme.on_surface);
                                ui.add_space(4.0);
                                let cnt = if tracks.is_empty() {
                                    meta.track_count.max(0) as usize
                                } else {
                                    tracks.len()
                                };
                                let sub = if meta.creator_name.trim().is_empty() {
                                    format!("{cnt} {}", state.t("首歌曲", "tracks"))
                                } else {
                                    format!(
                                        "{} · {cnt} {}",
                                        meta.creator_name,
                                        state.t("首", "tracks")
                                    )
                                };
                                ui.label(
                                    RichText::new(sub)
                                        .size(12.8)
                                        .color(theme.on_surface_variant),
                                );
                                ui.add_space(12.0);
                                if !tracks.is_empty()
                                    && filled_pill_button(
                                        ui,
                                        state.t("播放全部", "Play All"),
                                        Some(Icon::Play),
                                        theme.primary,
                                        theme.on_primary,
                                    )
                                    .clicked()
                                {
                                    state.play_track(tracks[0].clone(), tracks.clone());
                                }
                            });
                        });
                    });

                    ui.add_space(14.0);
                    if tracks.is_empty() {
                        if render_async_track_state_card(
                            ui,
                            is_loading,
                            error.as_deref(),
                            state.t("正在加载歌单曲目…", "Loading playlist tracks…"),
                            state.t("歌单暂无歌曲", "No tracks in this playlist"),
                            state.t("重试", "Retry"),
                            state.t("刷新", "Refresh"),
                            state.t("歌单加载失败", "Failed to load playlist"),
                            theme,
                        ) {
                            state.load_netease_playlist_tracks(meta);
                        }
                    } else {
                        render_segmented_tracks(ui, &tracks, state, theme);
                    }
                    ui.add_space(bottom_pad);
                });
        });
}

pub fn show_netease_album_detail(
    ui: &mut Ui,
    meta: &NeteaseAlbumMeta,
    state: &mut BusicState,
    theme: &BusicTheme,
) {
    let bottom_pad = state.insets.bottom + 106.0;
    let cached = state.netease_album_cache.contains_key(&meta.id);
    let mut is_loading = state.netease_album_loading.contains(&meta.id);
    let error = state.netease_album_errors.get(&meta.id).cloned();
    if !cached && !is_loading && error.is_none() {
        state.load_netease_album_tracks(meta);
        is_loading = true;
    }
    let tracks = state
        .netease_album_cache
        .get(&meta.id)
        .cloned()
        .unwrap_or_default();
    egui::Frame::new()
        .inner_margin(Margin {
            left: 16,
            right: 16,
            top: (state.insets.top as i8).max(8),
            bottom: 0,
        })
        .show(ui, |ui| {
            let back = top_bar(ui, state.t("专辑", "Album"), theme, true, |_| {});
            if back {
                state.go_back();
            }
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(12.0);

                    // MD3 Hero Header Card — serves as the exact shared-element landing target for covers
                    tonal_card_frame(theme.surface_container_low, 28).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let (art_r, _) =
                                ui.allocate_exact_size(vec2(104.0, 104.0), Sense::hover());
                            let cur_route = Route::NeteaseAlbumDetail(meta.clone());
                            let flying = state.report_shared_dest_artwork(&cur_route, art_r, 22.0);
                            if !flying {
                                paint_artwork_rect(
                                    ui,
                                    art_r,
                                    22.0,
                                    meta.cover_url.as_deref(),
                                    None,
                                    None,
                                    palette_for_seed(&meta.name),
                                    &mut state.artwork,
                                );
                            }
                            ui.add_space(12.0);
                            let info_w = (ui.available_width() - 4.0).max(120.0);
                            ui.vertical(|ui| {
                                ui.set_max_width(info_w);
                                bold_label(ui, &meta.name, 18.0, theme.on_surface);
                                ui.add_space(4.0);
                                let cnt = if tracks.is_empty() {
                                    meta.track_count.max(0) as usize
                                } else {
                                    tracks.len()
                                };
                                let sub = if meta.artist.trim().is_empty() {
                                    format!("{cnt} {}", state.t("首歌曲", "tracks"))
                                } else if cnt > 0 {
                                    format!("{} · {cnt} {}", meta.artist, state.t("首", "tracks"))
                                } else {
                                    meta.artist.clone()
                                };
                                ui.label(
                                    RichText::new(sub)
                                        .size(12.8)
                                        .color(theme.on_surface_variant),
                                );
                                ui.add_space(12.0);
                                if !tracks.is_empty()
                                    && filled_pill_button(
                                        ui,
                                        state.t("播放专辑", "Play Album"),
                                        Some(Icon::Play),
                                        theme.primary,
                                        theme.on_primary,
                                    )
                                    .clicked()
                                {
                                    state.play_track(tracks[0].clone(), tracks.clone());
                                }
                            });
                        });
                    });

                    ui.add_space(14.0);
                    if tracks.is_empty() {
                        if render_async_track_state_card(
                            ui,
                            is_loading,
                            error.as_deref(),
                            state.t("正在加载专辑曲目…", "Loading album tracks…"),
                            state.t("专辑暂无歌曲", "No tracks in this album"),
                            state.t("重试", "Retry"),
                            state.t("刷新", "Refresh"),
                            state.t("专辑加载失败", "Failed to load album"),
                            theme,
                        ) {
                            state.load_netease_album_tracks(meta);
                        }
                    } else {
                        render_segmented_tracks(ui, &tracks, state, theme);
                    }
                    ui.add_space(bottom_pad);
                });
        });
}

pub fn show_qq_library(ui: &mut Ui, state: &mut BusicState, theme: &BusicTheme) {
    let bottom_pad = state.insets.bottom + 106.0;
    egui::Frame::new()
        .inner_margin(Margin {
            left: 16,
            right: 16,
            top: (state.insets.top as i8).max(8),
            bottom: 0,
        })
        .show(ui, |ui| {
            let back = top_bar(
                ui,
                state.t("QQ 音乐曲库", "QQ Music Library"),
                theme,
                true,
                |ui| {
                    if filled_pill_button(
                        ui,
                        state.t("账号", "Account"),
                        None,
                        theme.surface_container_high,
                        theme.on_surface,
                    )
                    .clicked()
                    {
                        state.show_qq_account_dialog = true;
                    }
                },
            );
            if back {
                state.go_back();
            }

            if state.qq_session.is_none() {
                ui.add_space(18.0);
                tonal_card_frame(theme.tertiary_container, 26).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    bold_label(
                        ui,
                        state.t("尚未登录 QQ 音乐", "Sign in to QQ Music"),
                        17.0,
                        theme.on_tertiary_container,
                    );
                    ui.add_space(12.0);
                    if filled_pill_button(
                        ui,
                        state.t("QQ / 微信扫码登录", "QR Sign In"),
                        None,
                        theme.tertiary,
                        theme.on_tertiary,
                    )
                    .clicked()
                    {
                        state.show_qq_account_dialog = true;
                        let m = state.qq_login_ui.method;
                        state.start_qq_qr_login(m);
                    }
                });
                return;
            }

            ui.add_space(10.0);
            let playlists = state.qq_playlists.clone();
            if state.qq_selected_dir_id.is_none() {
                if let Some(first) = playlists.first().cloned() {
                    state.load_qq_playlist_tracks(first);
                }
            }
            ScrollArea::horizontal()
                .id_salt("qq_pl_tabs")
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        for pl in &playlists {
                            let sel = state.qq_selected_dir_id == Some(pl.directory_id);
                            if pill_button(ui, &pl.name, sel, theme).clicked() {
                                state.load_qq_playlist_tracks(pl.clone());
                            }
                        }
                    });
                });

            ui.add_space(12.0);
            ScrollArea::vertical()
                .id_salt(("qq_tracks_scroll", state.qq_selected_dir_id))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if let Some(dir_id) = state.qq_selected_dir_id {
                        let selected_pl =
                            playlists.iter().find(|p| p.directory_id == dir_id).cloned();
                        let cached = state.qq_playlist_cache.contains_key(&dir_id);
                        let mut is_loading = state.qq_playlist_loading.contains(&dir_id);
                        let error = state.qq_playlist_errors.get(&dir_id).cloned();
                        if !cached && !is_loading && error.is_none() {
                            if let Some(pl) = selected_pl.clone() {
                                state.load_qq_playlist_tracks(pl);
                                is_loading = true;
                            }
                        }
                        let tracks = state
                            .qq_playlist_cache
                            .get(&dir_id)
                            .cloned()
                            .unwrap_or_default();
                        if tracks.is_empty() {
                            if render_async_track_state_card(
                                ui,
                                is_loading,
                                error.as_deref(),
                                state.t("正在加载歌单…", "Loading playlist…"),
                                state.t("歌单暂无歌曲", "No tracks in this playlist"),
                                state.t("重试", "Retry"),
                                state.t("刷新", "Refresh"),
                                state.t("歌单加载失败", "Failed to load playlist"),
                                theme,
                            ) {
                                if let Some(pl) = selected_pl {
                                    state.load_qq_playlist_tracks(pl);
                                }
                            }
                        } else {
                            if filled_pill_button(
                                ui,
                                state.t("播放全部", "Play All"),
                                Some(Icon::Play),
                                theme.primary,
                                theme.on_primary,
                            )
                            .clicked()
                            {
                                state.play_track(tracks[0].clone(), tracks.clone());
                            }
                            ui.add_space(12.0);
                            render_segmented_tracks(ui, &tracks, state, theme);
                        }
                    } else if state.qq_loading {
                        render_async_track_state_card(
                            ui,
                            true,
                            None,
                            state.t("正在加载歌单列表…", "Loading playlists…"),
                            "",
                            "",
                            "",
                            "",
                            theme,
                        );
                    }
                    ui.add_space(bottom_pad);
                });
        });
}

pub fn show_netease_login_dialog(ctx: &egui::Context, state: &mut BusicState, theme: &BusicTheme) {
    let title = state
        .t("登录网易云音乐", "NetEase Cloud Music Sign In")
        .to_string();
    let dismissed = modal_bottom_sheet(
        ctx,
        "netease_login_sheet",
        &title,
        0.82,
        theme,
        state.insets.bottom,
        |ui| {
            if let Some(tab) = connected_button_group(
                ui,
                "ncm_login_tabs",
                &[
                    (NeteaseLoginTab::Qr, state.t("扫码登录", "QR Code")),
                    (NeteaseLoginTab::App, state.t("客户端授权", "App Login")),
                    (NeteaseLoginTab::Cookie, "Cookie"),
                ],
                state.netease_login_ui.tab,
                theme,
            ) {
                state.netease_login_ui.tab = tab;
                if (tab == NeteaseLoginTab::Qr || tab == NeteaseLoginTab::App)
                    && state.netease_login_ui.qr_key.is_none()
                {
                    state.start_netease_qr_login();
                }
            }

            ui.add_space(16.0);

            match state.netease_login_ui.tab {
                NeteaseLoginTab::Qr | NeteaseLoginTab::App => {
                    ui.vertical_centered(|ui| {
                        if let Some(tex) = &state.netease_login_ui.qr_texture {
                            let img_size = vec2(204.0, 204.0);
                            let (r, _) = ui.allocate_exact_size(img_size, Sense::hover());
                            ui.painter().rect_filled(
                                r.expand(10.0),
                                CornerRadius::same(22),
                                Color32::WHITE,
                            );
                            ui.painter().image(
                                tex.id(),
                                r,
                                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                                Color32::WHITE,
                            );
                        } else {
                            ui.label(
                                RichText::new(state.t("正在生成二维码…", "Generating QR…"))
                                    .color(theme.on_surface_variant),
                            );
                        }
                        ui.add_space(14.0);
                        ui.label(
                            RichText::new(&state.netease_login_ui.qr_status)
                                .size(13.5)
                                .color(theme.on_surface_variant),
                        );
                        ui.add_space(14.0);
                        ui.horizontal(|ui| {
                            if filled_pill_button(
                                ui,
                                state.t("刷新二维码", "Refresh"),
                                Some(Icon::Refresh),
                                theme.surface_container_high,
                                theme.on_surface,
                            )
                            .clicked()
                            {
                                state.start_netease_qr_login();
                            }
                            if state.netease_login_ui.tab == NeteaseLoginTab::App {
                                if let Some(url) = state.netease_login_ui.qr_url.clone() {
                                    if filled_pill_button(
                                        ui,
                                        state.t("跳转客户端", "Open App"),
                                        None,
                                        theme.primary,
                                        theme.on_primary,
                                    )
                                    .clicked()
                                    {
                                        if !state.platform.open_url(&url) {
                                            let _ = state
                                                .platform
                                                .launch_package("com.netease.cloudmusic");
                                        }
                                    }
                                }
                            } else if let Some(png) = state.netease_login_ui.qr_png.clone() {
                                if filled_pill_button(
                                    ui,
                                    state.t("保存并打开", "Save & Open"),
                                    None,
                                    theme.primary,
                                    theme.on_primary,
                                )
                                .clicked()
                                {
                                    if let Some(uri) =
                                        state.platform.save_qr_to_gallery(&png, "busic_ncm_qr")
                                    {
                                        state.netease_login_ui.saved_qr_uri = Some(uri);
                                        state.show_toast(
                                            state
                                                .t("二维码已保存至相册", "QR saved to Gallery")
                                                .to_string(),
                                        );
                                    }
                                    let _ = state.platform.launch_package("com.netease.cloudmusic");
                                }
                            }
                        });
                    });
                }
                NeteaseLoginTab::Cookie => {
                    ui.label(
                        RichText::new(state.t(
                            "粘贴包含 MUSIC_U 的完整 Cookie 字符串：",
                            "Paste your Cookie containing MUSIC_U:",
                        ))
                        .size(13.0)
                        .color(theme.on_surface_variant),
                    );
                    ui.add_space(8.0);
                    let cookie_id = egui::Id::unique("ncm_cookie_edit");
                    let (ime_sub, ime_dis) = apply_pending_android_ime_before_edit(
                        ui.ctx(),
                        cookie_id,
                        &mut state.netease_login_ui.cookie_input,
                    );
                    let prev_cookie = state.netease_login_ui.cookie_input.clone();
                    let frame_resp = egui::Frame::new()
                        .fill(theme.surface_container_highest)
                        .corner_radius(CornerRadius::same(18))
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.add(
                                egui::TextEdit::multiline(&mut state.netease_login_ui.cookie_input)
                                    .id(cookie_id)
                                    .frame(egui::Frame::NONE)
                                    .desired_rows(4)
                                    .desired_width(ui.available_width())
                                    .hint_text("MUSIC_U=..."),
                            )
                        });
                    finalize_android_ime_after_edit(
                        ui,
                        &frame_resp.inner,
                        frame_resp.response.rect,
                        false,
                        &state.netease_login_ui.cookie_input,
                        &prev_cookie,
                        false,
                        ime_sub,
                        ime_dis,
                    );
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        if filled_pill_button(
                            ui,
                            state.t("从剪贴板粘贴", "Paste"),
                            None,
                            theme.surface_container_high,
                            theme.on_surface,
                        )
                        .clicked()
                        {
                            if let Some(clip) = state.platform.get_clipboard_text() {
                                state.netease_login_ui.cookie_input = clip.clone();
                                queue_ime_sync_text(ui.ctx(), &clip);
                            }
                        }
                        if filled_pill_button(
                            ui,
                            if state.netease_login_ui.cookie_busy {
                                state.t("验证中…", "Verifying…")
                            } else {
                                state.t("验证并登录", "Sign In")
                            },
                            None,
                            theme.primary,
                            theme.on_primary,
                        )
                        .clicked()
                        {
                            state.submit_netease_cookie();
                        }
                    });
                }
            }

            if let Some(err) = &state.netease_login_ui.error {
                ui.add_space(8.0);
                ui.label(RichText::new(err).size(12.5).color(theme.error));
            }
        },
    );
    if dismissed {
        state.close_netease_login_dialog();
    }
}

pub fn show_qq_account_dialog(ctx: &egui::Context, state: &mut BusicState, theme: &BusicTheme) {
    let title = state.t("QQ 音乐账号", "QQ Music Account").to_string();
    let dismissed = modal_bottom_sheet(
        ctx,
        "qq_account_sheet",
        &title,
        0.82,
        theme,
        state.insets.bottom,
        |ui| {
            if let Some(sess) = state.qq_session.clone() {
                tonal_card_frame(theme.tertiary_container, 24).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    bold_label(
                        ui,
                        &sess.account.nickname,
                        18.0,
                        theme.on_tertiary_container,
                    );
                    ui.label(
                        RichText::new(format!("ID: {}", sess.account.id))
                            .size(12.5)
                            .color(theme.on_tertiary_container.gamma_multiply(0.8)),
                    );
                });
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    if filled_pill_button(
                        ui,
                        state.t("刷新歌单", "Refresh"),
                        Some(Icon::Refresh),
                        theme.secondary_container,
                        theme.on_secondary_container,
                    )
                    .clicked()
                    {
                        state.refresh_qq_playlists();
                    }
                    if filled_pill_button(
                        ui,
                        state.t("退出登录", "Sign Out"),
                        None,
                        theme.error_container,
                        theme.on_error_container,
                    )
                    .clicked()
                    {
                        state.logout_qq();
                    }
                });
                return;
            }

            if let Some(method) = connected_button_group(
                ui,
                "qq_login_method",
                &[
                    (QqMusicLoginMethod::Qq, state.t("QQ 扫码", "QQ QR")),
                    (QqMusicLoginMethod::Wechat, state.t("微信扫码", "WeChat QR")),
                ],
                state.qq_login_ui.method,
                theme,
            ) {
                state.start_qq_qr_login(method);
            }
            ui.add_space(16.0);

            ui.vertical_centered(|ui| {
                if let Some(tex) = &state.qq_login_ui.qr_texture {
                    let (r, _) = ui.allocate_exact_size(vec2(204.0, 204.0), Sense::hover());
                    ui.painter().rect_filled(
                        r.expand(10.0),
                        CornerRadius::same(22),
                        Color32::WHITE,
                    );
                    ui.painter().image(
                        tex.id(),
                        r,
                        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                } else {
                    ui.label(
                        RichText::new(state.t("正在加载二维码…", "Loading QR code…"))
                            .color(theme.on_surface_variant),
                    );
                }
                ui.add_space(12.0);
                ui.label(
                    RichText::new(&state.qq_login_ui.qr_status)
                        .size(13.5)
                        .color(theme.on_surface_variant),
                );
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    if filled_pill_button(
                        ui,
                        state.t("刷新", "Refresh"),
                        Some(Icon::Refresh),
                        theme.surface_container_high,
                        theme.on_surface,
                    )
                    .clicked()
                    {
                        let m = state.qq_login_ui.method;
                        state.start_qq_qr_login(m);
                    }
                    if let Some(png) = state.qq_login_ui.qr_png.clone() {
                        if filled_pill_button(
                            ui,
                            state.t("保存二维码并打开", "Save & Open"),
                            None,
                            theme.primary,
                            theme.on_primary,
                        )
                        .clicked()
                        {
                            if let Some(uri) =
                                state.platform.save_qr_to_gallery(&png, "busic_qq_qr")
                            {
                                state.qq_login_ui.saved_qr_uri = Some(uri);
                                state.show_toast(
                                    state
                                        .t("二维码已保存至相册", "QR saved to Gallery")
                                        .to_string(),
                                );
                            }
                            let _ = state
                                .platform
                                .launch_package(state.qq_login_ui.method.package_name());
                        }
                    }
                });
            });
        },
    );
    if dismissed {
        state.close_qq_account_dialog();
    }
}

pub fn show_qq_playlist_picker(ctx: &egui::Context, state: &mut BusicState, theme: &BusicTheme) {
    let Some(track) = state.qq_playlist_picker_track.clone() else {
        return;
    };
    let title = state.t("收藏到歌单", "Add to QQ Playlist").to_string();
    let dismissed = modal_bottom_sheet(
        ctx,
        "qq_playlist_picker",
        &title,
        0.65,
        theme,
        state.insets.bottom,
        |ui| {
            if track.qq_music_song_id().is_none() {
                ui.label(state.t("仅支持 QQ 音乐曲目", "Only QQ Music tracks are supported"));
                return;
            }
            let Some(session) = state.qq_session.clone() else {
                ui.label(state.t("请先登录账号", "Sign in first"));
                return;
            };
            let hint_new_pl = state.t("新建歌单名…", "New playlist…").to_string();
            let create_lbl = state.t("创建", "Create").to_string();
            ui.horizontal(|ui| {
                let field_w = (ui.available_width() - 88.0).max(120.0);
                let submitted = ui
                    .allocate_ui(vec2(field_w, 44.0), |ui| {
                        m3e_text_field(
                            ui,
                            &mut state.new_qq_playlist_name,
                            &hint_new_pl,
                            Some(Icon::Plus),
                            theme,
                        )
                        .1
                    })
                    .inner;
                if submitted
                    || filled_pill_button(ui, &create_lbl, None, theme.primary, theme.on_primary)
                        .clicked()
                {
                    let name = state.new_qq_playlist_name.trim().to_string();
                    if !name.is_empty() {
                        state.new_qq_playlist_name.clear();
                        let s = session.clone();
                        let trk = track.clone();
                        let tx = state.tx.clone();
                        std::thread::spawn(move || match qqmusic::create_playlist(&s, &name) {
                            Ok(created) => {
                                let _ = qqmusic::edit_playlist(&s, &created, &trk, true);
                                let _ = tx.send(WorkerEvent::QqActionDone(format!(
                                    "已创建并收藏到「{name}」"
                                )));
                            }
                            Err(err) => {
                                let _ = tx.send(WorkerEvent::QqError(err));
                            }
                        });
                        state.qq_playlist_picker_track = None;
                    }
                }
            });
            ui.add_space(12.0);
            let pls = state.qq_playlists.clone();
            let len = pls.len();
            ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                for (idx, pl) in pls.iter().enumerate() {
                    let (rect, resp) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 54.0), Sense::click());
                    ui.painter().rect_filled(
                        rect,
                        segmented_item_radius(idx, len, 20, 6),
                        theme.surface_container,
                    );
                    paint_medium_text(
                        ui.painter(),
                        pos2(rect.left() + 14.0, rect.center().y),
                        Align2::LEFT_CENTER,
                        &format!("{} ({})", pl.name, pl.count),
                        14.5,
                        theme.on_surface,
                    );
                    if resp.clicked() {
                        let s = session.clone();
                        let pl_clone = pl.clone();
                        let pl_name = pl.name.clone();
                        let trk = track.clone();
                        let tx = state.tx.clone();
                        std::thread::spawn(move || {
                            match qqmusic::edit_playlist(&s, &pl_clone, &trk, true) {
                                Ok(()) => {
                                    let _ = tx.send(WorkerEvent::QqActionDone(format!(
                                        "已添加到「{pl_name}」"
                                    )));
                                }
                                Err(err) => {
                                    let _ = tx.send(WorkerEvent::QqError(err));
                                }
                            }
                        });
                        state.qq_playlist_picker_track = None;
                    }
                }
            });
        },
    );
    if dismissed {
        state.qq_playlist_picker_track = None;
    }
}

pub fn render_track_list_card(
    ui: &mut Ui,
    tracks: &[busic_core::model::AudioTrack],
    state: &mut BusicState,
    theme: &BusicTheme,
) {
    render_segmented_tracks(ui, tracks, state, theme);
}
