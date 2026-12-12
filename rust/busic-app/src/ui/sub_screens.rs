use busic_core::i18n::AppLanguageOption;
use busic_core::model::{
    AudioTrack, LibrarySubTab, Md3ColorSeed, NeteaseQuality, OnlineSourceKind, OpenSourceComponent,
    PlayMode, SleepTimerOption, ThemeColorSource, ThemeMode, TrackSortOrder, TrackSource,
    format_duration_ms, palette_for_seed,
};
use egui::{
    Align, Align2, Color32, CornerRadius, Id, Layout, Margin, Rect, RichText, ScrollArea, Sense,
    Stroke, Ui, UiBuilder, pos2, vec2,
};

use crate::platform::PermissionKind;
use crate::state::{
    BusicState, Route, SearchTab, SharedArtworkHero, SharedBadgeHero, SharedBadgeShape,
    SharedElementOrigin,
};
use crate::ui::components::{
    apply_pending_android_ime_before_edit, bold_label, card_frame, connected_button_group,
    filled_pill_button, finalize_android_ime_after_edit, group_label, icon_button, m3e_text_field,
    modal_bottom_sheet, paint_artwork_rect, paint_bold_text, paint_medium_text, pill_button,
    queue_ime_open, queue_ime_sync_text, render_segmented_tracks, toggle_switch, tonal_card_frame,
    top_bar, truncate_to_width,
};
use crate::ui::icons::{Icon, paint_icon};
use crate::ui::motion::{SpringSpec, animate_spring, animate_spring_from, set_spring_state};
use crate::ui::shapes::{paint_elevation_shadow, paint_scallop, segmented_item_radius};
use crate::ui::theme::{BusicTheme, font_medium, font_regular};

pub fn show_local_music(ui: &mut Ui, state: &mut BusicState, theme: &BusicTheme) {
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
                state.t("本地音乐", "Local Music"),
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
                        state.trigger_local_scan();
                    }
                },
            );
            if back {
                state.go_back();
            }

            ui.add_space(10.0);

            let song_cnt = state.filtered_local_tracks().len();
            let alb_cnt = state.local_albums().len();
            let fld_cnt = state.local_folders().len();
            let s_lbl = format!("{} ({song_cnt})", state.t("歌曲", "Songs"));
            let a_lbl = format!("{} ({alb_cnt})", state.t("专辑", "Albums"));
            let f_lbl = format!("{} ({fld_cnt})", state.t("文件夹", "Folders"));
            if let Some(tab) = connected_button_group(
                ui,
                "local_sub_tabs",
                &[
                    (LibrarySubTab::Songs, s_lbl.as_str()),
                    (LibrarySubTab::Albums, a_lbl.as_str()),
                    (LibrarySubTab::Folders, f_lbl.as_str()),
                ],
                state.library_sub_tab,
                theme,
            ) {
                state.library_sub_tab = tab;
            }

            ui.add_space(12.0);

            if !state.platform.has_permission(PermissionKind::Audio) {
                tonal_card_frame(theme.tertiary_container, 26).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    bold_label(
                        ui,
                        state.t("需要音频访问权限", "Audio Permission Needed"),
                        16.0,
                        theme.on_tertiary_container,
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(state.t(
                            "授权读取本地音频权限即可扫描设备内的 FLAC / MP3 / M4A 歌曲。",
                            "Grant permission to scan FLAC / MP3 / M4A files on device.",
                        ))
                        .size(13.5)
                        .color(theme.on_tertiary_container.gamma_multiply(0.8)),
                    );
                    ui.add_space(12.0);
                    if filled_pill_button(
                        ui,
                        state.t("授予音频权限", "Grant Audio Permission"),
                        None,
                        theme.tertiary,
                        theme.on_tertiary,
                    )
                    .clicked()
                    {
                        state.platform.request_permission(PermissionKind::Audio);
                    }
                });
                return;
            }

            ScrollArea::vertical()
                .id_salt(("local_music_scroll", state.library_sub_tab as u8))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    match state.library_sub_tab {
                        LibrarySubTab::Songs => {
                            let tracks = state.filtered_local_tracks();
                            if tracks.is_empty() {
                                card_frame(theme, 24).show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.label(
                                        RichText::new(if state.local_scanning {
                                            state.t("正在扫描本地音频…", "Scanning local audio…")
                                        } else {
                                            state.t(
                                                "未发现本地音频文件",
                                                "No local audio tracks found",
                                            )
                                        })
                                        .color(theme.on_surface_variant),
                                    );
                                });
                            } else {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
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

                                    let (sh_rect, sh_resp) =
                                        ui.allocate_exact_size(vec2(44.0, 39.0), Sense::click());
                                    ui.painter().rect_filled(
                                        sh_rect,
                                        CornerRadius::same(16),
                                        theme.secondary_container,
                                    );
                                    paint_icon(
                                        ui.painter(),
                                        sh_rect.center(),
                                        17.0,
                                        Icon::Shuffle,
                                        theme.on_secondary_container,
                                    );
                                    if sh_resp.clicked() {
                                        state.engine.set_play_mode(PlayMode::Shuffle);
                                        state.play_track(tracks[0].clone(), tracks.clone());
                                    }

                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        let sort_lbl = match state.track_sort {
                                            TrackSortOrder::Default => {
                                                state.t("默认排序", "Default")
                                            }
                                            TrackSortOrder::Title => state.t("按标题", "Title"),
                                            TrackSortOrder::Artist => state.t("按歌手", "Artist"),
                                            TrackSortOrder::Duration => {
                                                state.t("按时长", "Duration")
                                            }
                                        };
                                        if filled_pill_button(
                                            ui,
                                            sort_lbl,
                                            None,
                                            theme.surface_container_high,
                                            theme.on_surface_variant,
                                        )
                                        .clicked()
                                        {
                                            state.track_sort = state.track_sort.next();
                                        }
                                    });
                                });
                                ui.add_space(10.0);
                                render_segmented_tracks(ui, &tracks, state, theme);
                            }
                        }
                        LibrarySubTab::Albums => {
                            let albums = state.local_albums();
                            let len = albums.len();
                            ui.spacing_mut().item_spacing.y = 3.0;
                            for (idx, alb) in albums.iter().enumerate() {
                                let (rect, resp) = ui.allocate_exact_size(
                                    vec2(ui.available_width(), 68.0),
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
                                    pos2(rect.left() + 34.0, rect.center().y),
                                    vec2(48.0, 48.0),
                                );
                                paint_artwork_rect(
                                    ui,
                                    cover,
                                    14.0,
                                    alb.album_art_uri.as_deref(),
                                    alb.tracks.first().map(|t| t.uri.as_str()),
                                    alb.tracks.first().and_then(|t| t.file_path.as_deref()),
                                    alb.palette,
                                    &mut state.artwork,
                                );
                                let tw = (rect.width() - 98.0).max(60.0);
                                let t_str = truncate_to_width(
                                    ui.painter(),
                                    &alb.title,
                                    font_medium(15.0),
                                    tw,
                                );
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
                                        "{} · {} {}",
                                        alb.artist,
                                        alb.tracks.len(),
                                        state.t("首", "tracks")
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
                                        Route::AlbumDetail {
                                            title: alb.title.clone(),
                                            artist: alb.artist.clone(),
                                            tracks: alb.tracks.clone(),
                                            cover_uri: alb.album_art_uri.clone(),
                                        },
                                        SharedElementOrigin {
                                            card_key: format!("local_alb_{}", alb.id),
                                            card_rect: rect,
                                            launch_rect: rect,
                                            corner_radius: 18.0,
                                            container_fill: theme.surface_container_low,
                                            artwork: Some(SharedArtworkHero {
                                                rect: cover,
                                                launch_rect: cover,
                                                radius: 14.0,
                                                cover_url: alb.album_art_uri.clone(),
                                                track_uri: alb
                                                    .tracks
                                                    .first()
                                                    .map(|t| t.uri.clone()),
                                                file_path: alb
                                                    .tracks
                                                    .first()
                                                    .and_then(|t| t.file_path.clone()),
                                                palette: alb.palette,
                                            }),
                                            badge: None,
                                        },
                                    );
                                }
                            }
                            ui.spacing_mut().item_spacing.y = 10.0;
                        }
                        LibrarySubTab::Folders => {
                            render_folder_list(ui, state, theme);
                        }
                    }
                    ui.add_space(bottom_pad);
                });
        });
}

fn render_folder_list(ui: &mut Ui, state: &mut BusicState, theme: &BusicTheme) {
    let folders = state.local_folders();
    if folders.is_empty() {
        card_frame(theme, 24).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(state.t("暂无本地文件夹", "No folders found"))
                    .color(theme.on_surface_variant),
            );
        });
        return;
    }
    let len = folders.len();
    ui.spacing_mut().item_spacing.y = 3.0;
    for (idx, folder) in folders.iter().enumerate() {
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 66.0), Sense::click());
        let bg = if resp.hovered() {
            theme.surface_container
        } else {
            theme.surface_container_low
        };
        ui.painter()
            .rect_filled(rect, segmented_item_radius(idx, len, 22, 6), bg);
        let icon_box =
            Rect::from_center_size(pos2(rect.left() + 32.0, rect.center().y), vec2(42.0, 42.0));
        ui.painter()
            .rect_filled(icon_box, CornerRadius::same(14), theme.tertiary_container);
        paint_icon(
            ui.painter(),
            icon_box.center(),
            18.0,
            Icon::Folder,
            theme.on_tertiary_container,
        );
        let tw = (rect.width() - 96.0).max(60.0);
        let n_str = truncate_to_width(ui.painter(), &folder.name, font_medium(15.0), tw);
        paint_medium_text(
            ui.painter(),
            pos2(icon_box.right() + 12.0, rect.center().y - 9.5),
            Align2::LEFT_CENTER,
            &n_str,
            15.0,
            theme.on_surface,
        );
        ui.painter().text(
            pos2(icon_box.right() + 12.0, rect.center().y + 10.5),
            Align2::LEFT_CENTER,
            truncate_to_width(
                ui.painter(),
                &format!(
                    "{} {} · {}",
                    folder.tracks.len(),
                    state.t("首", "tracks"),
                    folder.path
                ),
                font_regular(11.8),
                tw,
            ),
            font_regular(11.8),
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
                Route::FolderDetail {
                    name: folder.name.clone(),
                    path: folder.path.clone(),
                },
                SharedElementOrigin {
                    card_key: format!("folder_{}", folder.path),
                    card_rect: rect,
                    launch_rect: rect,
                    corner_radius: 18.0,
                    container_fill: theme.surface_container_low,
                    artwork: None,
                    badge: Some(SharedBadgeHero {
                        center: icon_box.center(),
                        radius: 21.0,
                        shape: SharedBadgeShape::Squircle,
                        icon: Icon::Folder,
                        bg: theme.tertiary_container,
                        fg: theme.on_tertiary_container,
                        title: folder.name.clone(),
                        title_pos: pos2(icon_box.right() + 12.0, rect.center().y - 9.5),
                        title_size: 15.0,
                        title_color: theme.on_surface,
                    }),
                },
            );
        }
    }
    ui.spacing_mut().item_spacing.y = 10.0;
}

pub fn show_local_folders(ui: &mut Ui, state: &mut BusicState, theme: &BusicTheme) {
    let bottom_pad = state.insets.bottom + 106.0;
    egui::Frame::new()
        .inner_margin(Margin {
            left: 16,
            right: 16,
            top: (state.insets.top as i8).max(8),
            bottom: 0,
        })
        .show(ui, |ui| {
            if top_bar(
                ui,
                state.t("本地文件夹", "Local Folders"),
                theme,
                true,
                |_| {},
            ) {
                state.go_back();
            }
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(12.0);
                    render_folder_list(ui, state, theme);
                    ui.add_space(bottom_pad);
                });
        });
}

pub fn show_folder_detail(
    ui: &mut Ui,
    name: &str,
    path: &str,
    state: &mut BusicState,
    theme: &BusicTheme,
) {
    let bottom_pad = state.insets.bottom + 106.0;
    let tracks: Vec<AudioTrack> = state
        .filtered_local_tracks()
        .into_iter()
        .filter(|t| t.folder_path == path || (t.folder_path.is_empty() && t.folder_name == name))
        .collect();
    egui::Frame::new()
        .inner_margin(Margin {
            left: 16,
            right: 16,
            top: (state.insets.top as i8).max(8),
            bottom: 0,
        })
        .show(ui, |ui| {
            let back = top_bar(ui, name, theme, true, |ui| {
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
            if back {
                state.go_back();
            }
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(12.0);
                    render_segmented_tracks(ui, &tracks, state, theme);
                    ui.add_space(bottom_pad);
                });
        });
}

pub fn show_album_detail(
    ui: &mut Ui,
    title: &str,
    artist: &str,
    tracks: &[AudioTrack],
    cover_uri: Option<&str>,
    state: &mut BusicState,
    theme: &BusicTheme,
) {
    let bottom_pad = state.insets.bottom + 106.0;
    egui::Frame::new()
        .inner_margin(Margin {
            left: 16,
            right: 16,
            top: (state.insets.top as i8).max(8),
            bottom: 0,
        })
        .show(ui, |ui| {
            if top_bar(ui, state.t("专辑", "Album"), theme, true, |_| {}) {
                state.go_back();
            }
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(12.0);
                    tonal_card_frame(theme.primary_container, 28).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(vec2(96.0, 96.0), Sense::hover());
                            let cur_route = Route::AlbumDetail {
                                title: title.to_string(),
                                artist: artist.to_string(),
                                tracks: tracks.to_vec(),
                                cover_uri: cover_uri.map(|s| s.to_string()),
                            };
                            let flying = state.report_shared_dest_artwork(&cur_route, r, 20.0);
                            if !flying {
                                paint_artwork_rect(
                                    ui,
                                    r,
                                    20.0,
                                    cover_uri,
                                    tracks.first().map(|t| t.uri.as_str()),
                                    tracks.first().and_then(|t| t.file_path.as_deref()),
                                    palette_for_seed(title),
                                    &mut state.artwork,
                                );
                            }
                            ui.add_space(10.0);
                            ui.vertical(|ui| {
                                bold_label(ui, title, 19.0, theme.on_primary_container);
                                ui.label(
                                    RichText::new(artist)
                                        .size(13.5)
                                        .color(theme.on_primary_container.gamma_multiply(0.78)),
                                );
                                ui.add_space(10.0);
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
                                    state.play_track(tracks[0].clone(), tracks.to_vec());
                                }
                            });
                        });
                    });
                    ui.add_space(14.0);
                    render_segmented_tracks(ui, tracks, state, theme);
                    ui.add_space(bottom_pad);
                });
        });
}

pub fn show_favorites(ui: &mut Ui, state: &mut BusicState, theme: &BusicTheme) {
    let tracks = state.favorite_tracks();
    show_simple_track_page(ui, state.t("我喜欢", "Favorites"), &tracks, state, theme);
}

pub fn show_recent(ui: &mut Ui, state: &mut BusicState, theme: &BusicTheme) {
    let tracks = state.recent_tracks();
    show_simple_track_page(
        ui,
        state.t("最近播放", "Recently Played"),
        &tracks,
        state,
        theme,
    );
}

fn show_simple_track_page(
    ui: &mut Ui,
    title: &str,
    tracks: &[AudioTrack],
    state: &mut BusicState,
    theme: &BusicTheme,
) {
    let bottom_pad = state.insets.bottom + 106.0;
    egui::Frame::new()
        .inner_margin(Margin {
            left: 16,
            right: 16,
            top: (state.insets.top as i8).max(8),
            bottom: 0,
        })
        .show(ui, |ui| {
            let back = top_bar(ui, title, theme, true, |ui| {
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
                    state.play_track(tracks[0].clone(), tracks.to_vec());
                }
            });
            if back {
                state.go_back();
            }
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(12.0);
                    if tracks.is_empty() {
                        card_frame(theme, 24).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new(state.t("暂无歌曲", "No tracks yet"))
                                    .color(theme.on_surface_variant),
                            );
                        });
                    } else {
                        render_segmented_tracks(ui, tracks, state, theme);
                    }
                    ui.add_space(bottom_pad);
                });
        });
}

pub fn show_user_playlist_detail(
    ui: &mut Ui,
    playlist_id: &str,
    state: &mut BusicState,
    theme: &BusicTheme,
) {
    let Some(pl) = state
        .user_playlists
        .iter()
        .find(|p| p.id == playlist_id)
        .cloned()
    else {
        state.go_back();
        return;
    };
    let tracks = state.resolve_playlist_tracks(&pl);
    let is_hydrating = state.is_playlist_hydrating(&pl);
    if tracks.len() < pl.track_ids.len() && !is_hydrating {
        state.hydrate_missing_cloud_tracks();
    }
    let bottom_pad = state.insets.bottom + 106.0;
    egui::Frame::new()
        .inner_margin(Margin {
            left: 16,
            right: 16,
            top: (state.insets.top as i8).max(8),
            bottom: 0,
        })
        .show(ui, |ui| {
            let back = top_bar(ui, &pl.name, theme, true, |ui| {
                if icon_button(
                    ui,
                    38.0,
                    Icon::Trash,
                    16.0,
                    theme.error_container,
                    theme.on_error_container,
                )
                .clicked()
                {
                    state.delete_user_playlist(&pl.id);
                    state.go_back();
                }
            });
            if back {
                state.go_back();
            }
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(12.0);
                    if !tracks.is_empty() {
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
                    } else if is_hydrating || state.is_playlist_hydrating(&pl) {
                        card_frame(theme, 24).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new(
                                    state.t("正在加载歌单曲目…", "Loading playlist tracks…"),
                                )
                                .color(theme.on_surface_variant),
                            );
                        });
                    } else {
                        card_frame(theme, 24).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new(
                                    state
                                        .t("歌单为空，可在歌曲菜单中添加曲目", "Playlist is empty"),
                                )
                                .color(theme.on_surface_variant),
                            );
                        });
                    }
                    ui.add_space(bottom_pad);
                });
        });
}

pub fn show_online_sources(ui: &mut Ui, state: &mut BusicState, theme: &BusicTheme) {
    let bottom_pad = state.insets.bottom + 106.0;
    egui::Frame::new()
        .inner_margin(Margin {
            left: 16,
            right: 16,
            top: (state.insets.top as i8).max(8),
            bottom: 0,
        })
        .show(ui, |ui| {
            let back = top_bar(ui, state.t("扩展音源", "Online Sources"), theme, true, |ui| {
                if filled_pill_button(
                    ui,
                    state.t("添加", "Add"),
                    Some(Icon::Plus),
                    theme.primary,
                    theme.on_primary,
                )
                .clicked()
                {
                    state.new_source_name.clear();
                    state.new_source_url.clear();
                    state.show_add_online_source_dialog = true;
                }
            });
            if back {
                state.go_back();
            }
            ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.add_space(12.0);
                let sources = state.online_sources.clone();
                if sources.is_empty() {
                    card_frame(theme, 24).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new(state.t(
                                "支持直链音频、M3U/M3U8 歌单和 JSON 音频源。点击右上角「添加」配置。",
                                "Supports direct URLs, M3U/M3U8 playlists, and JSON audio feeds.",
                            ))
                            .color(theme.on_surface_variant),
                        );
                    });
                } else {
                    for src in &sources {
                        let count = state
                            .online_source_tracks
                            .get(&src.id)
                            .map(|v| v.len())
                            .unwrap_or(0);
                        card_frame(theme, 24).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    bold_label(ui, &src.name, 16.0, theme.on_surface);
                                    ui.label(
                                        RichText::new(format!(
                                            "{:?} · {count} {} · {}",
                                            src.kind,
                                            state.t("首", "tracks"),
                                            src.url
                                        ))
                                        .size(12.0)
                                        .color(theme.on_surface_variant),
                                    );
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if icon_button(
                                        ui,
                                        36.0,
                                        Icon::Trash,
                                        15.0,
                                        theme.error_container,
                                        theme.on_error_container,
                                    )
                                    .clicked()
                                    {
                                        state.remove_online_source(&src.id);
                                    }
                                    ui.add_space(6.0);
                                    if icon_button(
                                        ui,
                                        36.0,
                                        Icon::Refresh,
                                        15.0,
                                        theme.secondary_container,
                                        theme.on_secondary_container,
                                    )
                                    .clicked()
                                    {
                                        state.refresh_single_online_source(src.clone());
                                    }
                                });
                            });
                            if let Some(tracks) = state.online_source_tracks.get(&src.id).cloned() {
                                if !tracks.is_empty() {
                                    ui.add_space(10.0);
                                    render_segmented_tracks(ui, &tracks, state, theme);
                                }
                            }
                        });
                        ui.add_space(10.0);
                    }
                }
                ui.add_space(bottom_pad);
            });
        });
}

/// Compact MD3 tonal pill chip for recent searches & discovery suggestions.
fn paint_search_chip(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    label: &str,
    icon: Option<Icon>,
    bg: Color32,
    fg: Color32,
    icon_color: Color32,
) -> egui::Response {
    let font = font_medium(13.2);
    let shown = truncate_to_width(ui.painter(), label, font.clone(), 176.0);
    let galley = ui.painter().layout_no_wrap(shown.clone(), font, fg);
    let icon_w = if icon.is_some() { 18.0 } else { 0.0 };
    let desired = vec2((galley.size().x + 26.0 + icon_w).max(52.0), 36.0);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    let sc = animate_spring(
        ui.ctx(),
        Id::unique(("search_chip_sc", id_salt)),
        if resp.is_pointer_button_down_on() {
            0.94
        } else {
            1.0
        },
        SpringSpec::FAST_SPATIAL,
    );
    let draw = Rect::from_center_size(rect.center(), rect.size() * sc);
    let fill = if resp.is_pointer_button_down_on() {
        bg.gamma_multiply(0.90)
    } else {
        bg
    };
    ui.painter().rect_filled(draw, CornerRadius::same(18), fill);

    let total_w = galley.size().x + icon_w;
    let start_x = draw.center().x - total_w * 0.5;
    if let Some(ic) = icon {
        paint_icon(
            ui.painter(),
            pos2(start_x + 6.5, draw.center().y),
            13.5 * sc,
            ic,
            icon_color,
        );
        paint_medium_text(
            ui.painter(),
            pos2(start_x + icon_w, draw.center().y),
            Align2::LEFT_CENTER,
            &shown,
            13.2,
            fg,
        );
    } else {
        paint_medium_text(
            ui.painter(),
            draw.center(),
            Align2::CENTER_CENTER,
            &shown,
            13.2,
            fg,
        );
    }
    resp
}

/// Collects real, deduplicated discovery terms from loaded albums, daily tracks, and local library.
fn collect_search_discovery_terms(state: &BusicState) -> Vec<String> {
    let mut terms: Vec<String> = Vec::new();
    let push_term = |terms: &mut Vec<String>, raw: &str| {
        if terms.len() >= 10 {
            return;
        }
        let primary = raw.split(['/', '、', ',']).next().unwrap_or(raw).trim();
        if primary.is_empty()
            || primary.chars().count() < 2
            || primary.chars().count() > 16
            || primary.eq_ignore_ascii_case("unknown")
            || primary.eq_ignore_ascii_case("various artists")
            || primary == "未知歌手"
            || primary == "群星"
        {
            return;
        }
        if state
            .recent_searches
            .iter()
            .any(|r| r.eq_ignore_ascii_case(primary))
        {
            return;
        }
        if !terms.iter().any(|t| t.eq_ignore_ascii_case(primary)) {
            terms.push(primary.to_string());
        }
    };

    for alb in &state.netease_home_albums {
        push_term(&mut terms, &alb.artist);
    }
    for trk in &state.netease_daily_tracks {
        push_term(&mut terms, &trk.artist);
    }
    for trk in &state.local_tracks {
        push_term(&mut terms, &trk.artist);
    }
    if terms.len() < 6 {
        for alb in &state.netease_home_albums {
            push_term(&mut terms, &alb.name);
        }
    }
    terms
}

/// Centered sculptural MD3 Scallop emblem for clean empty states.
fn paint_search_empty_emblem(ui: &mut Ui, icon: Icon, title: &str, theme: &BusicTheme) {
    ui.add_space(36.0);
    ui.vertical_centered(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(72.0, 72.0), Sense::hover());
        paint_scallop(
            ui.painter(),
            r.center(),
            34.0,
            28.5,
            8,
            0.0,
            theme.surface_container_high,
        );
        paint_icon(ui.painter(), r.center(), 26.0, icon, theme.primary);
        ui.add_space(14.0);
        paint_medium_text(
            ui.painter(),
            pos2(r.center().x, ui.cursor().top() + 10.0),
            Align2::CENTER_CENTER,
            title,
            15.0,
            theme.on_surface_variant,
        );
        ui.add_space(24.0);
    });
}

/// Compact summary row with track count and tonal "Play All" pill.
fn paint_search_result_header(
    ui: &mut Ui,
    count_label: &str,
    tracks: &[AudioTrack],
    state: &mut BusicState,
    theme: &BusicTheme,
) {
    let avail_w = ui.available_width().max(120.0);
    let (row_r, _) = ui.allocate_exact_size(vec2(avail_w, 34.0), Sense::hover());
    paint_medium_text(
        ui.painter(),
        pos2(row_r.left() + 4.0, row_r.center().y),
        Align2::LEFT_CENTER,
        count_label,
        13.2,
        theme.on_surface_variant,
    );

    if !tracks.is_empty() {
        let play_lbl = state.t("播放全部", "Play All");
        let g = ui.painter().layout_no_wrap(
            play_lbl.to_string(),
            font_medium(12.8),
            theme.on_primary_container,
        );
        let btn_w = (g.size().x + 36.0).max(78.0);
        let btn_rect = Rect::from_min_size(
            pos2(row_r.right() - btn_w, row_r.center().y - 16.0),
            vec2(btn_w, 32.0),
        );
        let resp = ui.interact(btn_rect, Id::unique("search_play_all_btn"), Sense::click());
        let sc = animate_spring(
            ui.ctx(),
            Id::unique("search_play_all_sc"),
            if resp.is_pointer_button_down_on() {
                0.94
            } else {
                1.0
            },
            SpringSpec::FAST_SPATIAL,
        );
        let draw = Rect::from_center_size(btn_rect.center(), btn_rect.size() * sc);
        ui.painter()
            .rect_filled(draw, CornerRadius::same(16), theme.primary_container);
        let content_w = g.size().x + 16.0;
        let sx = draw.center().x - content_w * 0.5;
        paint_icon(
            ui.painter(),
            pos2(sx + 5.5, draw.center().y),
            12.5 * sc,
            Icon::Play,
            theme.on_primary_container,
        );
        paint_medium_text(
            ui.painter(),
            pos2(sx + 16.0, draw.center().y),
            Align2::LEFT_CENTER,
            play_lbl,
            12.8,
            theme.on_primary_container,
        );
        if resp.clicked() {
            state.play_track(tracks[0].clone(), tracks.to_vec());
        }
    }
}

pub fn show_search(ui: &mut Ui, state: &mut BusicState, theme: &BusicTheme) {
    // Bottom dock is hidden on Search; `insets.bottom` already includes Android IME height.
    let bottom_pad = state.insets.bottom + 24.0;
    let ctx = ui.ctx().clone();

    egui::Frame::new()
        .inner_margin(Margin {
            left: 16,
            right: 16,
            top: (state.insets.top.round() as i8).saturating_add(8).max(12),
            bottom: 0,
        })
        .show(ui, |ui| {
            // ===== 1. Unified MD3 Docked Search Bar (exact 52dp full-width pill) =====
            let edit_id = Id::unique("busic_search_input");
            let was_focused = ctx.memory(|m| m.has_focus(edit_id));
            let (ime_sub, ime_dis) =
                apply_pending_android_ime_before_edit(&ctx, edit_id, &mut state.search_query);
            let prev_val = state.search_query.clone();

            let mut back_clicked = false;
            let mut clear_clicked = false;
            let mut submit_btn_clicked = false;

            let search_hint = state
                .t("搜索歌曲、歌手或专辑", "Search songs, artists, albums")
                .to_string();
            let avail_w = ui.available_width().max(180.0);
            let (bar_rect, _) = ui.allocate_exact_size(vec2(avail_w, 52.0), Sense::hover());

            // Borderless tonal pill fill; crisp MD3 primary focus ring only while active
            ui.painter().rect_filled(
                bar_rect,
                CornerRadius::same(26),
                theme.surface_container_high,
            );
            if was_focused {
                ui.painter().rect_stroke(
                    bar_rect.shrink(0.75),
                    CornerRadius::same(26),
                    Stroke::new(1.5, theme.primary),
                    egui::StrokeKind::Inside,
                );
            }

            // Integrated leading Back button (exact vertical center)
            let back_rect = Rect::from_center_size(
                pos2(bar_rect.left() + 26.0, bar_rect.center().y),
                vec2(40.0, 40.0),
            );
            let bresp = ui.interact(back_rect, Id::unique("search_bar_back"), Sense::click());
            let bsc = animate_spring(
                &ctx,
                Id::unique("search_bar_back_sc"),
                if bresp.is_pointer_button_down_on() {
                    0.88
                } else {
                    1.0
                },
                SpringSpec::FAST_SPATIAL,
            );
            if bresp.is_pointer_button_down_on() || bresp.hovered() {
                ui.painter().circle_filled(
                    back_rect.center(),
                    19.0 * bsc,
                    theme.surface_container_highest,
                );
            }
            paint_icon(
                ui.painter(),
                back_rect.center(),
                19.0 * bsc,
                Icon::Back,
                theme.on_surface,
            );
            if bresp.clicked() {
                back_clicked = true;
            }

            // Trailing buttons inside the pill (exact vertical center)
            let has_text = !state.search_query.is_empty();
            let text_left = bar_rect.left() + 50.0;
            let text_right = if has_text {
                // Primary Search circle button (rightmost)
                let sub_rect = Rect::from_center_size(
                    pos2(bar_rect.right() - 26.0, bar_rect.center().y),
                    vec2(38.0, 38.0),
                );
                let sresp = ui.interact(sub_rect, Id::unique("search_bar_submit"), Sense::click());
                let ssc = animate_spring(
                    &ctx,
                    Id::unique("search_bar_submit_sc"),
                    if sresp.is_pointer_button_down_on() {
                        0.90
                    } else {
                        1.0
                    },
                    SpringSpec::FAST_SPATIAL,
                );
                ui.painter()
                    .circle_filled(sub_rect.center(), 18.5 * ssc, theme.primary);
                paint_icon(
                    ui.painter(),
                    sub_rect.center(),
                    16.5 * ssc,
                    Icon::Search,
                    theme.on_primary,
                );
                if sresp.clicked() {
                    submit_btn_clicked = true;
                }

                // Compact Clear (×) button to the left of Submit
                let clr_rect = Rect::from_center_size(
                    pos2(bar_rect.right() - 64.0, bar_rect.center().y),
                    vec2(32.0, 38.0),
                );
                let cresp = ui.interact(clr_rect, Id::unique("search_bar_clear"), Sense::click());
                let csc = animate_spring(
                    &ctx,
                    Id::unique("search_bar_clear_sc"),
                    if cresp.is_pointer_button_down_on() {
                        0.88
                    } else {
                        1.0
                    },
                    SpringSpec::FAST_SPATIAL,
                );
                ui.painter().circle_filled(
                    clr_rect.center(),
                    12.0 * csc,
                    theme.surface_container_highest,
                );
                paint_icon(
                    ui.painter(),
                    clr_rect.center(),
                    10.5 * csc,
                    Icon::Close,
                    theme.on_surface_variant,
                );
                if cresp.clicked() {
                    state.search_query.clear();
                    state.online_search_results.clear();
                    state.online_search_loading = false;
                    clear_clicked = true;
                    queue_ime_sync_text(&ctx, "");
                }

                bar_rect.right() - 84.0
            } else {
                paint_icon(
                    ui.painter(),
                    pos2(bar_rect.right() - 26.0, bar_rect.center().y),
                    18.0,
                    Icon::Search,
                    theme.on_surface_variant.gamma_multiply(0.58),
                );
                bar_rect.right() - 48.0
            };

            // Center single-line TextEdit spanning the full 52dp pill height so `Align2::LEFT_CENTER`
            // aligns hint text, typed text, and caret to the exact `bar_rect.center().y` (never offset
            // by global `style.spacing.interact_size.y = 40.0`).
            let edit_w = (text_right - text_left).max(80.0);
            let text_edit_rect = Rect::from_min_max(
                pos2(text_left, bar_rect.top()),
                pos2(text_left + edit_w, bar_rect.bottom()),
            );
            let text_tap_rect = Rect::from_min_max(
                pos2(text_left - 4.0, bar_rect.top()),
                pos2(text_right + 4.0, bar_rect.bottom()),
            );
            let edit = ui
                .scope_builder(
                    UiBuilder::new()
                        .max_rect(text_edit_rect)
                        .layout(Layout::left_to_right(Align::Center)),
                    |ui| {
                        ui.spacing_mut().interact_size.y = 0.0;
                        ui.add(
                            egui::TextEdit::singleline(&mut state.search_query)
                                .id(edit_id)
                                .frame(egui::Frame::NONE)
                                .margin(Margin::ZERO)
                                .align(Align2::LEFT_CENTER)
                                .desired_width(edit_w)
                                .min_size(vec2(edit_w, bar_rect.height()))
                                .font(font_regular(15.2))
                                .text_color(theme.on_surface)
                                .hint_text(
                                    RichText::new(&search_hint)
                                        .size(15.2)
                                        .color(theme.on_surface_variant.gamma_multiply(0.68)),
                                ),
                        )
                    },
                )
                .inner;

            if back_clicked {
                edit.surrender_focus();
                state.go_back();
            } else {
                // Auto-focus once cleanly AFTER the route entrance transition settles;
                // `gained_focus()` on the next frame triggers a single clean `open_ime`.
                if state.search_needs_autofocus && !state.is_route_transitioning() {
                    state.search_needs_autofocus = false;
                    edit.request_focus();
                    ctx.request_repaint();
                }

                let ime_submitted = finalize_android_ime_after_edit(
                    ui,
                    &edit,
                    text_tap_rect,
                    clear_clicked || submit_btn_clicked,
                    &state.search_query,
                    &prev_val,
                    true,
                    ime_sub,
                    ime_dis,
                );

                if clear_clicked {
                    edit.request_focus();
                    queue_ime_open(&ctx, "", true);
                }

                if ime_submitted || submit_btn_clicked {
                    edit.surrender_focus();
                    let q = state.search_query.trim().to_string();
                    if !q.is_empty() {
                        match state.search_tab {
                            SearchTab::Online => state.trigger_online_search(),
                            SearchTab::Local => state.record_search_history(&q),
                        }
                    }
                }
            }

            // Precompute local matches for tab count & instant preview
            let trimmed_q = state.search_query.trim().to_string();
            let q_lower = trimmed_q.to_lowercase();
            let local_matches: Vec<AudioTrack> = if q_lower.is_empty() {
                state.all_library_tracks().into_iter().take(100).collect()
            } else {
                state
                    .all_library_tracks()
                    .into_iter()
                    .filter(|t| {
                        t.title.to_lowercase().contains(&q_lower)
                            || t.artist.to_lowercase().contains(&q_lower)
                            || t.album.to_lowercase().contains(&q_lower)
                    })
                    .take(100)
                    .collect()
            };

            // ===== 2. MD3 Connected Scope Selector =====
            ui.add_space(12.0);
            let online_lbl = if !trimmed_q.is_empty()
                && !state.online_search_loading
                && !state.online_search_results.is_empty()
            {
                format!(
                    "{} ({})",
                    state.t("在线搜索", "Online"),
                    state.online_search_results.len()
                )
            } else {
                state.t("在线搜索", "Online").to_string()
            };
            let local_lbl = if !trimmed_q.is_empty() && !local_matches.is_empty() {
                format!("{} ({})", state.t("本地曲库", "Local"), local_matches.len())
            } else {
                state.t("本地曲库", "Local").to_string()
            };

            if let Some(tab) = connected_button_group(
                ui,
                "search_scope_tabs",
                &[
                    (SearchTab::Online, online_lbl.as_str()),
                    (SearchTab::Local, local_lbl.as_str()),
                ],
                state.search_tab,
                theme,
            ) {
                state.search_tab = tab;
                if tab == SearchTab::Online
                    && !trimmed_q.is_empty()
                    && state.online_search_results.is_empty()
                    && !state.online_search_loading
                {
                    state.trigger_online_search();
                }
            }

            // ===== 3. Scrollable Content Area =====
            ui.add_space(12.0);
            let mut chip_query_to_run: Option<String> = None;

            ScrollArea::vertical()
                .id_salt(("search_results_scroll", state.search_tab as u8))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    match state.search_tab {
                        SearchTab::Online => {
                            if state.online_search_loading {
                                // Expressive MD3 3-dot tonal wave loader
                                let t = ctx.input(|i| i.time) as f32;
                                ctx.request_repaint();
                                card_frame(theme, 26).show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.add_space(14.0);
                                    ui.vertical_centered(|ui| {
                                        let (dots_r, _) = ui
                                            .allocate_exact_size(vec2(64.0, 22.0), Sense::hover());
                                        let dot_colors =
                                            [theme.primary, theme.secondary, theme.tertiary];
                                        for (i, col) in dot_colors.iter().enumerate() {
                                            let phase = t * 5.2 - i as f32 * 0.85;
                                            let lift = phase.sin().max(0.0);
                                            let cx = dots_r.center().x + (i as f32 - 1.0) * 18.0;
                                            let cy = dots_r.center().y - lift * 6.0;
                                            let rad = 4.2 + lift * 1.4;
                                            ui.painter().circle_filled(pos2(cx, cy), rad, *col);
                                        }
                                        ui.add_space(10.0);
                                        let loading_lbl = if state.is_zh() {
                                            format!("正在搜索 “{trimmed_q}”")
                                        } else {
                                            format!("Searching \"{trimmed_q}\"")
                                        };
                                        ui.label(
                                            RichText::new(loading_lbl)
                                                .size(13.8)
                                                .color(theme.on_surface_variant),
                                        );
                                    });
                                    ui.add_space(14.0);
                                });
                            } else if !state.online_search_results.is_empty() {
                                let tracks = state.online_search_results.clone();
                                let cnt_lbl = if state.is_zh() {
                                    format!("{} 首结果", tracks.len())
                                } else {
                                    format!("{} results", tracks.len())
                                };
                                paint_search_result_header(ui, &cnt_lbl, &tracks, state, theme);
                                ui.add_space(8.0);
                                render_segmented_tracks(ui, &tracks, state, theme);
                            } else if trimmed_q.is_empty() {
                                // Idle Discovery View: Recent Searches + Dynamic Quick Discovery
                                let recent = state.recent_searches.clone();
                                let discovery = collect_search_discovery_terms(state);

                                if !recent.is_empty() {
                                    let hdr_w = ui.available_width().max(120.0);
                                    let (hr, _) =
                                        ui.allocate_exact_size(vec2(hdr_w, 28.0), Sense::hover());
                                    paint_bold_text(
                                        ui.painter(),
                                        pos2(hr.left() + 4.0, hr.center().y),
                                        Align2::LEFT_CENTER,
                                        state.t("最近搜索", "Recent Searches"),
                                        13.5,
                                        theme.on_surface_variant,
                                    );
                                    let clr_lbl = state.t("清空", "Clear");
                                    let cg = ui.painter().layout_no_wrap(
                                        clr_lbl.to_string(),
                                        font_medium(12.5),
                                        theme.primary,
                                    );
                                    let clr_r = Rect::from_min_size(
                                        pos2(hr.right() - cg.size().x - 16.0, hr.top()),
                                        vec2(cg.size().x + 16.0, 28.0),
                                    );
                                    let clr_resp = ui.interact(
                                        clr_r,
                                        Id::unique("search_clear_history"),
                                        Sense::click(),
                                    );
                                    paint_medium_text(
                                        ui.painter(),
                                        clr_r.center(),
                                        Align2::CENTER_CENTER,
                                        clr_lbl,
                                        12.5,
                                        theme.primary,
                                    );
                                    if clr_resp.clicked() {
                                        state.recent_searches.clear();
                                    }

                                    ui.add_space(2.0);
                                    ui.horizontal_wrapped(|ui| {
                                        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                                        for (idx, term) in recent.iter().enumerate() {
                                            if paint_search_chip(
                                                ui,
                                                ("recent", idx, term.as_str()),
                                                term,
                                                Some(Icon::Clock),
                                                theme.surface_container_high,
                                                theme.on_surface,
                                                theme.on_surface_variant,
                                            )
                                            .clicked()
                                            {
                                                chip_query_to_run = Some(term.clone());
                                            }
                                        }
                                    });
                                    ui.add_space(16.0);
                                }

                                if !discovery.is_empty() {
                                    let hdr_w = ui.available_width().max(120.0);
                                    let (hr, _) =
                                        ui.allocate_exact_size(vec2(hdr_w, 22.0), Sense::hover());
                                    paint_bold_text(
                                        ui.painter(),
                                        pos2(hr.left() + 4.0, hr.center().y),
                                        Align2::LEFT_CENTER,
                                        state.t("快速探索", "Explore"),
                                        13.5,
                                        theme.on_surface_variant,
                                    );
                                    ui.add_space(2.0);
                                    ui.horizontal_wrapped(|ui| {
                                        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                                        for (idx, term) in discovery.iter().enumerate() {
                                            let highlighted = idx < 3;
                                            let (bg, fg, ic_col, ic) = if highlighted {
                                                (
                                                    theme.secondary_container,
                                                    theme.on_secondary_container,
                                                    theme.on_secondary_container,
                                                    Some(Icon::Sparkles),
                                                )
                                            } else {
                                                (
                                                    theme.surface_container_low,
                                                    theme.on_surface,
                                                    theme.on_surface_variant,
                                                    None,
                                                )
                                            };
                                            if paint_search_chip(
                                                ui,
                                                ("disc", idx, term.as_str()),
                                                term,
                                                ic,
                                                bg,
                                                fg,
                                                ic_col,
                                            )
                                            .clicked()
                                            {
                                                chip_query_to_run = Some(term.clone());
                                            }
                                        }
                                    });
                                } else if recent.is_empty() {
                                    paint_search_empty_emblem(
                                        ui,
                                        Icon::Search,
                                        state.t("搜索音乐", "Search Music"),
                                        theme,
                                    );
                                }
                            } else {
                                // Non-empty query with no online results yet
                                let already_searched = state
                                    .recent_searches
                                    .first()
                                    .is_some_and(|s| s == &trimmed_q);
                                if already_searched {
                                    paint_search_empty_emblem(
                                        ui,
                                        Icon::Search,
                                        state.t("未找到相关结果", "No results found"),
                                        theme,
                                    );
                                    ui.vertical_centered(|ui| {
                                        ui.horizontal(|ui| {
                                            if filled_pill_button(
                                                ui,
                                                state.t("重试", "Retry"),
                                                Some(Icon::Refresh),
                                                theme.primary_container,
                                                theme.on_primary_container,
                                            )
                                            .clicked()
                                            {
                                                state.trigger_online_search();
                                            }
                                            if !local_matches.is_empty()
                                                && filled_pill_button(
                                                    ui,
                                                    state.t("查看本地匹配", "View Local"),
                                                    None,
                                                    theme.surface_container_high,
                                                    theme.on_surface,
                                                )
                                                .clicked()
                                            {
                                                state.search_tab = SearchTab::Local;
                                            }
                                        });
                                    });
                                } else {
                                    // Instant action tile while typing before pressing Search
                                    let tile_w = ui.available_width().max(120.0);
                                    let (tr, tresp) =
                                        ui.allocate_exact_size(vec2(tile_w, 56.0), Sense::click());
                                    let tsc = animate_spring(
                                        &ctx,
                                        Id::unique("search_action_tile_sc"),
                                        if tresp.is_pointer_button_down_on() {
                                            0.97
                                        } else {
                                            1.0
                                        },
                                        SpringSpec::FAST_SPATIAL,
                                    );
                                    let draw = Rect::from_center_size(tr.center(), tr.size() * tsc);
                                    ui.painter().rect_filled(
                                        draw,
                                        CornerRadius::same(22),
                                        theme.primary_container,
                                    );
                                    let ic_c = pos2(draw.left() + 28.0, draw.center().y);
                                    ui.painter().circle_filled(ic_c, 16.0, theme.primary);
                                    paint_icon(
                                        ui.painter(),
                                        ic_c,
                                        14.5,
                                        Icon::Search,
                                        theme.on_primary,
                                    );
                                    let prompt_lbl = if state.is_zh() {
                                        format!("在线搜索 “{trimmed_q}”")
                                    } else {
                                        format!("Search \"{trimmed_q}\"")
                                    };
                                    let shown = truncate_to_width(
                                        ui.painter(),
                                        &prompt_lbl,
                                        font_medium(14.8),
                                        (draw.width() - 96.0).max(80.0),
                                    );
                                    paint_medium_text(
                                        ui.painter(),
                                        pos2(draw.left() + 54.0, draw.center().y),
                                        Align2::LEFT_CENTER,
                                        &shown,
                                        14.8,
                                        theme.on_primary_container,
                                    );
                                    paint_icon(
                                        ui.painter(),
                                        pos2(draw.right() - 22.0, draw.center().y),
                                        16.0,
                                        Icon::ChevronRight,
                                        theme.on_primary_container.gamma_multiply(0.8),
                                    );
                                    if tresp.clicked() {
                                        edit.surrender_focus();
                                        state.trigger_online_search();
                                    }

                                    // Show instant local library preview underneath if matching tracks exist
                                    if !local_matches.is_empty() {
                                        ui.add_space(18.0);
                                        let hdr_w = ui.available_width().max(120.0);
                                        let (hr, _) = ui
                                            .allocate_exact_size(vec2(hdr_w, 24.0), Sense::hover());
                                        paint_bold_text(
                                            ui.painter(),
                                            pos2(hr.left() + 4.0, hr.center().y),
                                            Align2::LEFT_CENTER,
                                            state.t("本地曲库匹配", "In Your Library"),
                                            13.5,
                                            theme.on_surface_variant,
                                        );
                                        ui.add_space(8.0);
                                        let preview: Vec<AudioTrack> =
                                            local_matches.iter().take(5).cloned().collect();
                                        render_segmented_tracks(ui, &preview, state, theme);
                                    }
                                }
                            }
                        }
                        SearchTab::Local => {
                            if local_matches.is_empty() {
                                paint_search_empty_emblem(
                                    ui,
                                    Icon::MusicNote,
                                    if trimmed_q.is_empty() {
                                        state.t("本地曲库暂无歌曲", "No local tracks")
                                    } else {
                                        state.t("未找到匹配的本地歌曲", "No matching local tracks")
                                    },
                                    theme,
                                );
                                if !trimmed_q.is_empty() {
                                    ui.vertical_centered(|ui| {
                                        if filled_pill_button(
                                            ui,
                                            state.t("在线搜索该关键词", "Search Online"),
                                            Some(Icon::Search),
                                            theme.primary_container,
                                            theme.on_primary_container,
                                        )
                                        .clicked()
                                        {
                                            edit.surrender_focus();
                                            state.search_tab = SearchTab::Online;
                                            state.trigger_online_search();
                                        }
                                    });
                                }
                            } else {
                                let cnt_lbl = if state.is_zh() {
                                    format!("{} 首本地歌曲", local_matches.len())
                                } else {
                                    format!("{} local tracks", local_matches.len())
                                };
                                paint_search_result_header(
                                    ui,
                                    &cnt_lbl,
                                    &local_matches,
                                    state,
                                    theme,
                                );
                                ui.add_space(8.0);
                                render_segmented_tracks(ui, &local_matches, state, theme);
                            }
                        }
                    }
                    ui.add_space(bottom_pad);
                });

            if let Some(term) = chip_query_to_run {
                state.search_query = term.clone();
                queue_ime_sync_text(&ctx, &term);
                edit.surrender_focus();
                match state.search_tab {
                    SearchTab::Online => state.trigger_online_search(),
                    SearchTab::Local => state.record_search_history(&term),
                }
            }
        });
}

pub fn show_settings(ui: &mut Ui, state: &mut BusicState, theme: &BusicTheme) {
    let bottom_pad = state.insets.bottom + 106.0;
    egui::Frame::new()
        .inner_margin(Margin {
            left: 16,
            right: 16,
            top: (state.insets.top as i8).max(8),
            bottom: 0,
        })
        .show(ui, |ui| {
            if top_bar(ui, state.t("设置与外观", "Settings"), theme, true, |_| {}) {
                state.go_back();
            }
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(12.0);

                    // ===== Group 1: MD3E Appearance & Dynamic Color =====
                    group_label(
                        ui,
                        state.t("MD3E 外观与动态取色", "MD3E Appearance & Color"),
                        theme,
                    );
                    ui.add_space(6.0);
                    ui.spacing_mut().item_spacing.y = 3.0;
                    let show_presets = state.settings.color_source == ThemeColorSource::Preset;
                    let group1_len = if show_presets { 4 } else { 3 };

                    // Item 0: Theme Mode
                    egui::Frame::new()
                        .fill(theme.surface_container_low)
                        .corner_radius(segmented_item_radius(0, group1_len, 24, 6))
                        .inner_margin(Margin::symmetric(16, 14))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                setting_icon_badge(
                                    ui,
                                    Icon::Palette,
                                    theme.primary_container,
                                    theme.on_primary_container,
                                );
                                ui.add_space(4.0);
                                bold_label(
                                    ui,
                                    state.t("深浅色主题", "Theme Mode"),
                                    15.0,
                                    theme.on_surface,
                                );
                            });
                            ui.add_space(10.0);
                            if let Some(mode) = connected_button_group(
                                ui,
                                "settings_theme_mode",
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

                    // Item 1: Dynamic Color Source (Wallpaper Monet by default, Artwork, or Preset)
                    egui::Frame::new()
                        .fill(theme.surface_container_low)
                        .corner_radius(segmented_item_radius(1, group1_len, 24, 6))
                        .inner_margin(Margin::symmetric(16, 14))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                setting_icon_badge(
                                    ui,
                                    Icon::Sparkles,
                                    theme.tertiary_container,
                                    theme.on_tertiary_container,
                                );
                                ui.add_space(4.0);
                                bold_label(
                                    ui,
                                    state.t("动态取色来源", "Dynamic Color Source"),
                                    14.8,
                                    theme.on_surface,
                                );
                            });
                            ui.add_space(10.0);
                            if let Some(src) = connected_button_group(
                                ui,
                                "settings_color_source",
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
                        });

                    // Item 2 (Conditional): Preset MD3 Color Swatches — only shown when "预设色阶" is active
                    let preset_reveal = animate_spring_from(
                        ui.ctx(),
                        egui::Id::unique("settings_preset_reveal"),
                        if show_presets { 1.0 } else { 0.0 },
                        if show_presets { 1.0 } else { 0.0 },
                        SpringSpec::FAST_SPATIAL,
                    )
                    .clamp(0.0, 1.0);
                    if show_presets {
                        egui::Frame::new()
                            .fill(theme.surface_container_low)
                            .corner_radius(segmented_item_radius(2, 4, 24, 6))
                            .inner_margin(Margin::symmetric(16, 14))
                            .show(ui, |ui| {
                                ui.multiply_opacity(preset_reveal.max(0.15));
                                ui.set_width(ui.available_width());
                                let cur_seed_name = if state.is_zh() {
                                    state.settings.color_seed.label_zh()
                                } else {
                                    state.settings.color_seed.label_en()
                                };
                                ui.horizontal(|ui| {
                                    bold_label(
                                        ui,
                                        state.t("预设主题色阶", "Preset Color Seed"),
                                        14.8,
                                        theme.on_surface,
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        bold_label(ui, cur_seed_name, 12.5, theme.primary);
                                    });
                                });
                                ui.add_space(10.0);
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 12.0;
                                    for seed in Md3ColorSeed::ALL {
                                        let [r, g, b] = seed.seed_rgb();
                                        let col = Color32::from_rgb(r, g, b);
                                        let selected = state.settings.color_seed == seed;
                                        let (sr, resp) = ui
                                            .allocate_exact_size(vec2(42.0, 42.0), Sense::click());
                                        if selected {
                                            ui.painter().circle_stroke(
                                                sr.center(),
                                                21.0,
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
                    }

                    // Final Item in Group 1: Language
                    egui::Frame::new()
                        .fill(theme.surface_container_low)
                        .corner_radius(segmented_item_radius(
                            if show_presets { 3 } else { 2 },
                            group1_len,
                            24,
                            6,
                        ))
                        .inner_margin(Margin::symmetric(16, 14))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                setting_icon_badge(
                                    ui,
                                    Icon::Globe,
                                    theme.secondary_container,
                                    theme.on_secondary_container,
                                );
                                ui.add_space(4.0);
                                bold_label(
                                    ui,
                                    state.t("界面语言", "App Language"),
                                    14.8,
                                    theme.on_surface,
                                );
                            });
                            ui.add_space(10.0);
                            if let Some(opt) = connected_button_group(
                                ui,
                                "settings_lang",
                                &[
                                    (AppLanguageOption::System, state.t("跟随系统", "Auto")),
                                    (AppLanguageOption::Chinese, "中文"),
                                    (AppLanguageOption::English, "English"),
                                ],
                                state.language_option,
                                theme,
                            ) {
                                state.set_language(opt);
                            }
                        });

                    ui.spacing_mut().item_spacing.y = 10.0;
                    ui.add_space(16.0);

                    // ===== Group 2: Playback & Audio =====
                    group_label(ui, state.t("播放与音频", "Playback & Audio"), theme);
                    ui.add_space(6.0);
                    ui.spacing_mut().item_spacing.y = 3.0;

                    let lbl_noisy = state
                        .t("拔出耳机自动暂停", "Pause on Audio Noisy")
                        .to_string();
                    let desc_noisy = state
                        .t(
                            "蓝牙断开或拔出有线耳机时暂停",
                            "Pause when headset disconnects",
                        )
                        .to_string();
                    segmented_toggle_row(
                        ui,
                        0,
                        5,
                        Icon::Headphones,
                        theme.primary_container,
                        theme.on_primary_container,
                        &lbl_noisy,
                        &desc_noisy,
                        &mut state.settings.pause_on_noisy,
                        theme,
                        &mut state.state_dirty,
                    );

                    let lbl_focus = state
                        .t("遵循系统音频焦点", "Handle System Audio Focus")
                        .to_string();
                    let desc_focus = state
                        .t(
                            "与其他媒体应用协调暂停与恢复",
                            "Coordinate with other media apps",
                        )
                        .to_string();
                    segmented_toggle_row(
                        ui,
                        1,
                        5,
                        Icon::MusicNote,
                        theme.secondary_container,
                        theme.on_secondary_container,
                        &lbl_focus,
                        &desc_focus,
                        &mut state.settings.handle_audio_focus,
                        theme,
                        &mut state.state_dirty,
                    );

                    let lbl_seamless = state
                        .t("无缝过渡与 DJ 混音", "Seamless DJ Transitions")
                        .to_string();
                    let desc_seamless = state
                        .t(
                            "提前分析节拍并在歌曲之间平滑混音",
                            "Analyze beats and mix tracks smoothly",
                        )
                        .to_string();
                    if segmented_toggle_row(
                        ui,
                        2,
                        5,
                        Icon::MusicNote,
                        theme.tertiary_container,
                        theme.on_tertiary_container,
                        &lbl_seamless,
                        &desc_seamless,
                        &mut state.settings.seamless_transition,
                        theme,
                        &mut state.state_dirty,
                    ) {
                        state
                            .engine
                            .set_seamless_transition(state.settings.seamless_transition);
                    }

                    let lbl_preview = state
                        .t("封面页实时歌词预览", "Cover Lyric Preview")
                        .to_string();
                    let desc_preview = state
                        .t(
                            "在全屏播放页标题下方展示歌词",
                            "Show active lyric on Cover page",
                        )
                        .to_string();
                    segmented_toggle_row(
                        ui,
                        3,
                        5,
                        Icon::Lyrics,
                        theme.tertiary_container,
                        theme.on_tertiary_container,
                        &lbl_preview,
                        &desc_preview,
                        &mut state.settings.lyrics_settings.show_cover_preview_lyric,
                        theme,
                        &mut state.state_dirty,
                    );

                    egui::Frame::new()
                        .fill(theme.surface_container_low)
                        .corner_radius(segmented_item_radius(4, 5, 24, 6))
                        .inner_margin(Margin::symmetric(16, 14))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            bold_label(
                                ui,
                                state.t("在线音质偏好", "Online Audio Quality"),
                                14.8,
                                theme.on_surface,
                            );
                            ui.add_space(10.0);
                            if let Some(q) = connected_button_group(
                                ui,
                                "settings_quality",
                                &[
                                    (NeteaseQuality::Standard, state.t("标准", "128k")),
                                    (NeteaseQuality::Exhigh, state.t("极高", "320k")),
                                    (NeteaseQuality::Lossless, state.t("无损", "FLAC")),
                                    (NeteaseQuality::Hires, "Hi-Res"),
                                ],
                                state.settings.netease_quality,
                                theme,
                            ) {
                                state.set_netease_quality(q);
                            }
                        });

                    ui.spacing_mut().item_spacing.y = 10.0;
                    ui.add_space(16.0);

                    // ===== Group 3: Tools & About =====
                    group_label(ui, state.t("更多", "More"), theme);
                    ui.add_space(6.0);
                    ui.spacing_mut().item_spacing.y = 3.0;
                    if segmented_icon_nav_row(
                        ui,
                        0,
                        4,
                        Icon::Sliders,
                        theme.tertiary_container,
                        theme.on_tertiary_container,
                        state.t("Breeze 端侧实时人声分轨", "Breeze Live Stem Separation"),
                        theme,
                    ) {
                        state.show_stem_mixer_sheet = true;
                    }
                    if segmented_icon_nav_row(
                        ui,
                        1,
                        4,
                        Icon::Cloud,
                        theme.secondary_container,
                        theme.on_secondary_container,
                        state.t("扩展音源管理", "Online Sources"),
                        theme,
                    ) {
                        state.navigate(Route::OnlineSources);
                    }
                    if segmented_icon_nav_row(
                        ui,
                        2,
                        4,
                        Icon::Info,
                        theme.primary_container,
                        theme.on_primary_container,
                        state.t("关于 Busic", "About Busic"),
                        theme,
                    ) {
                        state.navigate(Route::About);
                    }
                    if segmented_icon_nav_row(
                        ui,
                        3,
                        4,
                        Icon::Copy,
                        theme.surface_container_high,
                        theme.on_surface_variant,
                        state.t("开源许可", "Open-Source Licenses"),
                        theme,
                    ) {
                        state.navigate(Route::OpenSourceLicenses);
                    }
                    ui.spacing_mut().item_spacing.y = 10.0;

                    ui.add_space(bottom_pad);
                });
        });
}

fn setting_icon_badge(ui: &mut Ui, icon: Icon, bg: Color32, fg: Color32) {
    let (r, _) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::hover());
    ui.painter().rect_filled(r, CornerRadius::same(12), bg);
    paint_icon(ui.painter(), r.center(), 17.0, icon, fg);
}

#[allow(clippy::too_many_arguments)]
fn segmented_toggle_row(
    ui: &mut Ui,
    index: usize,
    len: usize,
    icon: Icon,
    badge_bg: Color32,
    badge_fg: Color32,
    title: &str,
    subtitle: &str,
    value: &mut bool,
    theme: &BusicTheme,
    dirty: &mut bool,
) -> bool {
    let mut changed = false;
    egui::Frame::new()
        .fill(theme.surface_container_low)
        .corner_radius(segmented_item_radius(index, len, 24, 6))
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                setting_icon_badge(ui, icon, badge_bg, badge_fg);
                ui.add_space(4.0);
                let tw = (ui.available_width() - 62.0).max(110.0);
                ui.vertical(|ui| {
                    ui.set_max_width(tw);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    bold_label(ui, title, 14.8, theme.on_surface);
                    ui.label(
                        RichText::new(subtitle)
                            .size(12.0)
                            .color(theme.on_surface_variant),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if toggle_switch(ui, value, theme).changed() {
                        *dirty = true;
                        changed = true;
                    }
                });
            });
        });
    changed
}

#[allow(clippy::too_many_arguments)]
fn segmented_icon_nav_row(
    ui: &mut Ui,
    index: usize,
    len: usize,
    icon: Icon,
    badge_bg: Color32,
    badge_fg: Color32,
    label: &str,
    theme: &BusicTheme,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 58.0), Sense::click());
    let bg = if resp.hovered() {
        theme.surface_container
    } else {
        theme.surface_container_low
    };
    ui.painter()
        .rect_filled(rect, segmented_item_radius(index, len, 24, 6), bg);
    let badge_rect =
        Rect::from_center_size(pos2(rect.left() + 34.0, rect.center().y), vec2(36.0, 36.0));
    ui.painter()
        .rect_filled(badge_rect, CornerRadius::same(12), badge_bg);
    paint_icon(ui.painter(), badge_rect.center(), 17.0, icon, badge_fg);

    paint_medium_text(
        ui.painter(),
        pos2(badge_rect.right() + 12.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        15.0,
        theme.on_surface,
    );
    paint_icon(
        ui.painter(),
        pos2(rect.right() - 18.0, rect.center().y),
        14.0,
        Icon::ChevronRight,
        theme.on_surface_variant,
    );
    resp.clicked()
}

fn segmented_nav_row(
    ui: &mut Ui,
    index: usize,
    len: usize,
    label: &str,
    theme: &BusicTheme,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 54.0), Sense::click());
    let bg = if resp.hovered() {
        theme.surface_container
    } else {
        theme.surface_container_low
    };
    ui.painter()
        .rect_filled(rect, segmented_item_radius(index, len, 24, 6), bg);
    paint_medium_text(
        ui.painter(),
        pos2(rect.left() + 16.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        15.0,
        theme.on_surface,
    );
    paint_icon(
        ui.painter(),
        pos2(rect.right() - 18.0, rect.center().y),
        14.0,
        Icon::ChevronRight,
        theme.on_surface_variant,
    );
    resp.clicked()
}

fn segmented_icon_detail_row(
    ui: &mut Ui,
    index: usize,
    len: usize,
    icon: Icon,
    badge_bg: Color32,
    badge_fg: Color32,
    title: &str,
    subtitle: &str,
    subtitle_color: Color32,
    theme: &BusicTheme,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 64.0), Sense::click());
    let bg = if resp.hovered() {
        theme.surface_container
    } else {
        theme.surface_container_low
    };
    ui.painter()
        .rect_filled(rect, segmented_item_radius(index, len, 24, 6), bg);
    let badge_rect =
        Rect::from_center_size(pos2(rect.left() + 34.0, rect.center().y), vec2(36.0, 36.0));
    ui.painter()
        .rect_filled(badge_rect, CornerRadius::same(12), badge_bg);
    paint_icon(ui.painter(), badge_rect.center(), 17.0, icon, badge_fg);

    let tx = badge_rect.right() + 12.0;
    let max_w = (rect.right() - 34.0 - tx).max(60.0);
    let t_clip = truncate_to_width(ui.painter(), title, font_medium(15.0), max_w);
    paint_medium_text(
        ui.painter(),
        pos2(tx, rect.center().y - 9.5),
        Align2::LEFT_CENTER,
        &t_clip,
        15.0,
        theme.on_surface,
    );
    let s_clip = truncate_to_width(ui.painter(), subtitle, font_regular(12.5), max_w);
    ui.painter().text(
        pos2(tx, rect.center().y + 10.5),
        Align2::LEFT_CENTER,
        s_clip,
        font_regular(12.5),
        subtitle_color,
    );
    paint_icon(
        ui.painter(),
        pos2(rect.right() - 18.0, rect.center().y),
        14.0,
        Icon::ChevronRight,
        theme.on_surface_variant,
    );
    resp.clicked()
}

pub fn show_about(ui: &mut Ui, state: &mut BusicState, theme: &BusicTheme) {
    let bottom_pad = state.insets.bottom + 106.0;
    egui::Frame::new()
        .inner_margin(Margin {
            left: 16,
            right: 16,
            top: (state.insets.top as i8).max(8),
            bottom: 0,
        })
        .show(ui, |ui| {
            if top_bar(
                ui,
                state.t("关于 Busic", "About Busic"),
                theme,
                true,
                |_| {},
            ) {
                state.go_back();
            }
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(18.0);
                    tonal_card_frame(theme.primary_container, 28).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.vertical_centered(|ui| {
                            let (badge, _) =
                                ui.allocate_exact_size(vec2(80.0, 80.0), Sense::hover());
                            paint_scallop(
                                ui.painter(),
                                badge.center(),
                                37.0,
                                32.0,
                                8,
                                0.0,
                                theme.primary,
                            );
                            paint_icon(
                                ui.painter(),
                                badge.center(),
                                30.0,
                                Icon::MusicNote,
                                theme.on_primary,
                            );
                            ui.add_space(12.0);
                            bold_label(
                                ui,
                                concat!(
                                    "Busic ",
                                    env!("CARGO_PKG_VERSION_MAJOR"),
                                    ".",
                                    env!("CARGO_PKG_VERSION_MINOR"),
                                ),
                                24.0,
                                theme.on_primary_container,
                            );
                            ui.add_space(2.0);
                            ui.label(
                                RichText::new(state.t("由 Rust 驱动", "Powered by Rust"))
                                    .size(13.5)
                                    .color(theme.on_primary_container.gamma_multiply(0.84)),
                            );
                        });
                    });
                    ui.add_space(14.0);
                    ui.spacing_mut().item_spacing.y = 3.0;
                    if segmented_icon_detail_row(
                        ui,
                        0,
                        3,
                        Icon::Person,
                        theme.primary_container,
                        theme.on_primary_container,
                        state.t("维护者", "Maintainer"),
                        "binbin323",
                        theme.on_surface_variant,
                        theme,
                    ) {
                        let _ = state.platform.open_url("https://github.com/binbin323");
                    }
                    if segmented_icon_detail_row(
                        ui,
                        1,
                        3,
                        Icon::Globe,
                        theme.tertiary_container,
                        theme.on_tertiary_container,
                        state.t("项目仓库", "Repository"),
                        "https://github.com/binbin323/Busic",
                        theme.primary,
                        theme,
                    ) {
                        let _ = state
                            .platform
                            .open_url("https://github.com/binbin323/Busic");
                    }
                    if segmented_icon_nav_row(
                        ui,
                        2,
                        3,
                        Icon::Copy,
                        theme.secondary_container,
                        theme.on_secondary_container,
                        state.t("查看开源组件许可", "View Open-Source Licenses"),
                        theme,
                    ) {
                        state.navigate(Route::OpenSourceLicenses);
                    }
                    ui.spacing_mut().item_spacing.y = 10.0;
                    ui.add_space(bottom_pad);
                });
        });
}

pub fn show_open_source_licenses(ui: &mut Ui, state: &mut BusicState, theme: &BusicTheme) {
    let bottom_pad = state.insets.bottom + 106.0;
    egui::Frame::new()
        .inner_margin(Margin {
            left: 16,
            right: 16,
            top: (state.insets.top as i8).max(8),
            bottom: 0,
        })
        .show(ui, |ui| {
            if top_bar(
                ui,
                state.t("开源许可", "Open-Source Licenses"),
                theme,
                true,
                |_| {},
            ) {
                state.go_back();
            }
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(12.0);
                    let total = OpenSourceComponent::ALL.len();
                    ui.spacing_mut().item_spacing.y = 3.0;
                    for (idx, c) in OpenSourceComponent::ALL.iter().enumerate() {
                        egui::Frame::new()
                            .fill(theme.surface_container_low)
                            .corner_radius(segmented_item_radius(idx, total, 22, 6))
                            .inner_margin(Margin::same(14))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    bold_label(ui, c.display_name(), 15.0, theme.on_surface);
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        bold_label(ui, c.license_name(), 12.0, theme.primary);
                                    });
                                });
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new(c.license_text())
                                        .size(11.8)
                                        .color(theme.on_surface_variant),
                                );
                            });
                    }
                    ui.spacing_mut().item_spacing.y = 10.0;
                    ui.add_space(bottom_pad);
                });
        });
}

// ===== MD3E Modal Sheets & Dialogs =====

pub fn show_queue_sheet(ctx: &egui::Context, state: &mut BusicState, theme: &BusicTheme) {
    let count = state.playback.queue.len();
    let title = format!("{} ({count})", state.t("播放队列", "Playback Queue"));
    let dismissed = modal_bottom_sheet(
        ctx,
        "queue_sheet",
        &title,
        0.74,
        theme,
        state.insets.bottom,
        |ui| {
            let queue = state.playback.queue.clone();
            let cur_idx = state.playback.current_index;
            let len = queue.len();
            ScrollArea::vertical().max_height(400.0).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                for (idx, track) in queue.iter().enumerate() {
                    let is_cur = cur_idx == Some(idx);
                    let (rect, resp) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 58.0), Sense::click());
                    let bg = if is_cur {
                        theme.secondary_container
                    } else {
                        theme.surface_container
                    };
                    let rad = if is_cur {
                        CornerRadius::same(18)
                    } else {
                        segmented_item_radius(idx, len, 20, 6)
                    };
                    ui.painter().rect_filled(rect, rad, bg);

                    let del_rect = Rect::from_center_size(
                        pos2(rect.right() - 24.0, rect.center().y),
                        vec2(32.0, 32.0),
                    );
                    let del_resp = ui.interact(
                        del_rect,
                        ui.make_persistent_id(("q_del", idx)),
                        Sense::click(),
                    );
                    let fg_main = if is_cur {
                        theme.on_secondary_container
                    } else {
                        theme.on_surface
                    };
                    let fg_sub = if is_cur {
                        theme.on_secondary_container.gamma_multiply(0.75)
                    } else {
                        theme.on_surface_variant
                    };
                    paint_icon(ui.painter(), del_rect.center(), 14.0, Icon::Close, fg_sub);

                    let tw = (del_rect.left() - rect.left() - 22.0).max(50.0);
                    let t_str =
                        truncate_to_width(ui.painter(), &track.title, font_medium(14.5), tw);
                    paint_medium_text(
                        ui.painter(),
                        pos2(rect.left() + 14.0, rect.center().y - 9.0),
                        Align2::LEFT_CENTER,
                        &t_str,
                        14.5,
                        fg_main,
                    );
                    ui.painter().text(
                        pos2(rect.left() + 14.0, rect.center().y + 10.5),
                        Align2::LEFT_CENTER,
                        truncate_to_width(ui.painter(), &track.artist, font_regular(12.0), tw),
                        font_regular(12.0),
                        fg_sub,
                    );
                    if del_resp.clicked() {
                        state.engine.remove_from_queue(idx);
                    } else if resp.clicked() {
                        state.engine.jump_to_queue_index(idx);
                    }
                }
            });
        },
    );
    if dismissed {
        state.show_queue_sheet = false;
    }
}

pub fn show_sleep_timer_sheet(ctx: &egui::Context, state: &mut BusicState, theme: &BusicTheme) {
    let title = state.t("定时关闭", "Sleep Timer").to_string();
    let dismissed = modal_bottom_sheet(
        ctx,
        "sleep_timer_sheet",
        &title,
        0.55,
        theme,
        state.insets.bottom,
        |ui| {
            if state.sleep_timer.active_option != SleepTimerOption::Off {
                let status = if state.sleep_timer.stop_after_current_track {
                    state
                        .t("将在当前歌曲播完后暂停", "Will pause after current track")
                        .to_string()
                } else {
                    format!(
                        "{}: {}",
                        state.t("剩余时间", "Remaining"),
                        format_duration_ms((state.sleep_timer.remaining_seconds as i64) * 1000)
                    )
                };
                tonal_card_frame(theme.tertiary_container, 20).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    bold_label(ui, &status, 13.8, theme.on_tertiary_container);
                });
                ui.add_space(12.0);
            }
            let opts = [
                (SleepTimerOption::Off, state.t("关闭", "Off")),
                (SleepTimerOption::Min15, state.t("15 分钟", "15 min")),
                (SleepTimerOption::Min30, state.t("30 分钟", "30 min")),
                (SleepTimerOption::Min45, state.t("45 分钟", "45 min")),
                (SleepTimerOption::Min60, state.t("60 分钟", "60 min")),
                (
                    SleepTimerOption::AfterTrack,
                    state.t("播完本曲", "After Track"),
                ),
            ];
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                for (opt, lbl) in opts {
                    if pill_button(ui, lbl, state.sleep_timer.active_option == opt, theme).clicked()
                    {
                        state.set_sleep_timer(opt);
                        state.show_sleep_timer_sheet = false;
                    }
                }
            });
        },
    );
    if dismissed {
        state.show_sleep_timer_sheet = false;
    }
}

pub fn show_track_action_sheet(ctx: &egui::Context, state: &mut BusicState, theme: &BusicTheme) {
    let Some(track) = state.track_action_target.clone() else {
        return;
    };
    let is_fav = state.is_track_favorited(&track);
    let show_qq = track.source == TrackSource::QqMusic && state.qq_session.is_some();
    let total = if show_qq { 4 } else { 3 };
    let dismissed = modal_bottom_sheet(
        ctx,
        "track_action_sheet",
        &track.title,
        0.58,
        theme,
        state.insets.bottom,
        |ui| {
            ui.label(
                RichText::new(format!("{} · {}", track.artist, track.album))
                    .size(12.5)
                    .color(theme.on_surface_variant),
            );
            ui.add_space(12.0);

            ui.spacing_mut().item_spacing.y = 3.0;
            if segmented_icon_nav_row(
                ui,
                0,
                total,
                Icon::Next,
                theme.primary_container,
                theme.on_primary_container,
                state.t("下一首播放", "Play Next"),
                theme,
            ) {
                state.engine.play_next_in_queue(track.clone());
                state.show_toast(
                    state
                        .t("已加入下一首播放", "Queued to play next")
                        .to_string(),
                );
                state.track_action_target = None;
            }
            if segmented_icon_nav_row(
                ui,
                1,
                total,
                if is_fav {
                    Icon::HeartFilled
                } else {
                    Icon::HeartOutline
                },
                theme.secondary_container,
                theme.on_secondary_container,
                if is_fav {
                    state.t("取消喜欢", "Remove from Favorites")
                } else {
                    state.t("加入我喜欢", "Add to Favorites")
                },
                theme,
            ) {
                state.toggle_favorite(&track);
                state.track_action_target = None;
            }
            if segmented_icon_nav_row(
                ui,
                2,
                total,
                Icon::Plus,
                theme.tertiary_container,
                theme.on_tertiary_container,
                state.t("添加到自建歌单", "Add to Playlist"),
                theme,
            ) {
                state.add_to_playlist_target = Some(track.clone());
                state.track_action_target = None;
            }
            if show_qq {
                if segmented_icon_nav_row(
                    ui,
                    3,
                    total,
                    Icon::Cloud,
                    theme.surface_container_high,
                    theme.on_surface,
                    state.t("收藏到 QQ 音乐歌单", "Add to QQ Music Playlist"),
                    theme,
                ) {
                    state.qq_playlist_picker_track = Some(track.clone());
                    state.track_action_target = None;
                }
            }
        },
    );
    if dismissed {
        state.track_action_target = None;
    }
}

pub fn show_add_to_playlist_sheet(ctx: &egui::Context, state: &mut BusicState, theme: &BusicTheme) {
    let Some(track) = state.add_to_playlist_target.clone() else {
        return;
    };
    let title = state.t("添加到自建歌单", "Add to Playlist").to_string();
    let dismissed = modal_bottom_sheet(
        ctx,
        "add_to_playlist_sheet",
        &title,
        0.62,
        theme,
        state.insets.bottom,
        |ui| {
            if filled_pill_button(
                ui,
                state.t("新建歌单", "New Playlist"),
                Some(Icon::Plus),
                theme.primary,
                theme.on_primary,
            )
            .clicked()
            {
                state.open_create_playlist_dialog();
            }
            ui.add_space(12.0);
            let pls = state.user_playlists.clone();
            let len = pls.len();
            ui.spacing_mut().item_spacing.y = 3.0;
            for (idx, pl) in pls.iter().enumerate() {
                if segmented_nav_row(
                    ui,
                    idx,
                    len,
                    &format!("{} ({})", pl.name, pl.track_ids.len()),
                    theme,
                ) {
                    state.add_track_to_playlist(&pl.id, &track);
                    state.add_to_playlist_target = None;
                }
            }
        },
    );
    if dismissed {
        state.add_to_playlist_target = None;
    }
}

const MAX_PLAYLIST_NAME_CHARS: usize = 40;

#[inline]
pub fn create_playlist_dialog_rect_id() -> Id {
    Id::unique("m3e_create_pl_dialog_rect")
}

pub fn show_create_playlist_dialog(
    ctx: &egui::Context,
    state: &mut BusicState,
    theme: &BusicTheme,
) {
    let screen = ctx.content_rect();
    let enter_id = Id::unique("m3e_create_pl_enter");
    let height_id = Id::unique("m3e_create_pl_last_h");
    let pos_y_id = Id::unique("m3e_create_pl_pos_y");
    let empty_err_id = Id::unique("m3e_create_pl_empty_err");

    // Compute exact visible region strictly above the soft keyboard (IME) so input & actions
    // are never covered even on compact screens or tall keyboards with candidate strips.
    let eff_ime_lift = if state.insets.ime_bottom > 1.0 {
        state.insets.ime_bottom
    } else if state.insets.bottom > 72.0 {
        state.insets.bottom
    } else {
        0.0
    };
    let safe_top = screen.top() + state.insets.top.max(24.0) + 14.0;
    let safe_bottom =
        (screen.bottom() - eff_ime_lift.max(state.insets.bottom) - 14.0).max(safe_top + 180.0);
    let last_h = ctx.data(|d| d.get_temp::<f32>(height_id).unwrap_or(246.0));
    let avail_h = (safe_bottom - safe_top).max(160.0);
    let center_ratio = if eff_ime_lift > 1.0 { 0.50 } else { 0.44 };
    let desired_cy = safe_top + avail_h * center_ratio;
    let target_y =
        (desired_cy - last_h * 0.5).clamp(safe_top, (safe_bottom - last_h).max(safe_top));

    if state.create_playlist_needs_autofocus {
        set_spring_state(ctx, enter_id, 0.0, 0.0);
        set_spring_state(ctx, pos_y_id, target_y, 0.0);
        ctx.data_mut(|d| d.insert_temp(empty_err_id, false));
    }

    let enter_t =
        animate_spring_from(ctx, enter_id, 0.0, 1.0, SpringSpec::FAST_SPATIAL).clamp(0.0, 1.0);
    let scrim_alpha = (138.0 * enter_t).round() as u8;

    let backdrop_id = Id::unique("create_playlist_dialog_backdrop");
    let card_id = Id::unique("create_playlist_dialog_card");

    let mut dismissed = false;
    egui::Area::new(backdrop_id)
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let resp = ui.allocate_rect(screen, Sense::click());
            ui.painter().rect_filled(
                screen,
                0.0,
                Color32::from_rgba_unmultiplied(0, 0, 0, scrim_alpha),
            );
            if resp.clicked() {
                dismissed = true;
            }
        });
    ctx.move_to_top(egui::LayerId::new(egui::Order::Foreground, backdrop_id));

    // Smoothly track vertical center while hard-clamping above keyboard on every frame
    let anim_y = animate_spring_from(ctx, pos_y_id, target_y, target_y, SpringSpec::FAST_SPATIAL);
    let card_y = anim_y.clamp(safe_top, (safe_bottom - last_h).max(safe_top));

    let card_w = (screen.width() - 36.0).min(412.0).max(240.0);
    let inner_w = (card_w - 40.0).max(180.0);
    let card_x = screen.center().x - card_w * 0.5;
    let enter_dy = (1.0 - enter_t) * 18.0;

    let pending_track_title = state
        .add_to_playlist_target
        .as_ref()
        .map(|t| t.title.clone());
    let title = state.t("新建本地歌单", "New Local Playlist").to_string();
    let subtitle = if let Some(track_title) = &pending_track_title {
        if state.is_zh() {
            format!("创建后将自动加入「{track_title}」")
        } else {
            format!("Will add \"{track_title}\" after creating")
        }
    } else {
        state
            .t("自由整理本地与收藏曲目", "Organize local & favorite tracks")
            .to_string()
    };
    let hint = state
        .t("给歌单起个名字…", "Name your playlist…")
        .to_string();
    let cancel_lbl = state.t("取消", "Cancel").to_string();
    let create_lbl = if pending_track_title.is_some() {
        state.t("创建并添加", "Create & Add").to_string()
    } else {
        state.t("创建歌单", "Create").to_string()
    };
    let presets: [&str; 4] = if state.is_zh() {
        ["深夜循环", "通勤路上", "学习专注", "运动燃脂"]
    } else {
        ["Late Night", "Commute", "Focus", "Workout"]
    };

    let mut do_create = false;
    let mut edit_id_opt: Option<Id> = None;

    let card_resp = egui::Area::new(card_id)
        .order(egui::Order::Foreground)
        .fixed_pos(pos2(
            card_x,
            (card_y + enter_dy).min((safe_bottom - last_h).max(safe_top)),
        ))
        .constrain(false)
        .show(ctx, |ui| {
            ui.set_width(card_w);
            ui.set_max_width(card_w);
            ui.multiply_opacity(enter_t);

            let shadow_slot = Rect::from_min_size(ui.cursor().min, vec2(card_w, last_h));
            paint_elevation_shadow(
                ui.painter(),
                shadow_slot,
                28.0,
                1.0 * enter_t,
                Color32::BLACK,
                theme.dark,
            );

            egui::Frame::new()
                .fill(theme.surface_container_low)
                .corner_radius(CornerRadius::same(28))
                .stroke(Stroke::new(
                    1.0,
                    theme
                        .outline_variant
                        .gamma_multiply(if theme.dark { 0.42 } else { 0.28 }),
                ))
                .inner_margin(Margin::symmetric(20, 18))
                .show(ui, |ui| {
                    ui.set_width(inner_w);
                    ui.set_max_width(inner_w);

                    // ===== Expressive Header (Icon Badge + Title/Subtitle + Close) =====
                    let (hdr_r, _) = ui.allocate_exact_size(vec2(inner_w, 46.0), Sense::hover());
                    let badge_c = pos2(hdr_r.left() + 22.0, hdr_r.center().y);
                    ui.painter().rect_filled(
                        Rect::from_center_size(badge_c, vec2(44.0, 44.0)),
                        CornerRadius::same(16),
                        theme.primary_container,
                    );
                    paint_icon(
                        ui.painter(),
                        badge_c,
                        20.0,
                        Icon::Queue,
                        theme.on_primary_container,
                    );
                    let plus_badge_c = pos2(badge_c.x + 15.0, badge_c.y + 15.0);
                    ui.painter()
                        .circle_filled(plus_badge_c, 8.5, theme.surface_container_low);
                    ui.painter().circle_filled(plus_badge_c, 7.0, theme.primary);
                    paint_icon(
                        ui.painter(),
                        plus_badge_c,
                        8.5,
                        Icon::Plus,
                        theme.on_primary,
                    );

                    let close_r = Rect::from_center_size(
                        pos2(hdr_r.right() - 16.0, hdr_r.center().y),
                        vec2(32.0, 32.0),
                    );
                    let close_resp =
                        ui.interact(close_r, Id::unique("create_pl_close"), Sense::click());
                    let close_sc = animate_spring(
                        ctx,
                        Id::unique("create_pl_close_sc"),
                        if close_resp.is_pointer_button_down_on() {
                            0.88
                        } else {
                            1.0
                        },
                        SpringSpec::FAST_SPATIAL,
                    );
                    ui.painter().circle_filled(
                        close_r.center(),
                        16.0 * close_sc,
                        theme.surface_container_high,
                    );
                    paint_icon(
                        ui.painter(),
                        close_r.center(),
                        13.5 * close_sc,
                        Icon::Close,
                        theme.on_surface_variant,
                    );
                    if close_resp.clicked() {
                        dismissed = true;
                    }

                    let tx = hdr_r.left() + 56.0;
                    let tw = (close_r.left() - tx - 10.0).max(80.0);
                    let title_s = truncate_to_width(
                        ui.painter(),
                        &title,
                        crate::ui::theme::font_bold(18.0),
                        tw,
                    );
                    paint_bold_text(
                        ui.painter(),
                        pos2(tx, hdr_r.center().y - 9.0),
                        Align2::LEFT_CENTER,
                        &title_s,
                        18.0,
                        theme.on_surface,
                    );
                    let sub_s = truncate_to_width(ui.painter(), &subtitle, font_regular(12.2), tw);
                    ui.painter().text(
                        pos2(tx, hdr_r.center().y + 10.5),
                        Align2::LEFT_CENTER,
                        sub_s,
                        font_regular(12.2),
                        theme.on_surface_variant,
                    );

                    ui.add_space(16.0);

                    // ===== Elevated Pill Text Input with Auto-Focus & Max-Length Guard =====
                    let (edit, submitted) = m3e_text_field(
                        ui,
                        &mut state.new_playlist_name,
                        &hint,
                        Some(Icon::MusicNote),
                        theme,
                    );
                    edit_id_opt = Some(edit.id);

                    // Clamp to MAX_PLAYLIST_NAME_CHARS Unicode characters
                    let char_count = state.new_playlist_name.chars().count();
                    if char_count > MAX_PLAYLIST_NAME_CHARS {
                        state.new_playlist_name = state
                            .new_playlist_name
                            .chars()
                            .take(MAX_PLAYLIST_NAME_CHARS)
                            .collect();
                        queue_ime_sync_text(ctx, &state.new_playlist_name);
                    }

                    if state.create_playlist_needs_autofocus {
                        state.create_playlist_needs_autofocus = false;
                        edit.request_focus();
                        ctx.request_repaint();
                    }

                    let trimmed = state.new_playlist_name.trim().to_string();
                    let char_count = state.new_playlist_name.chars().count();
                    let is_duplicate = !trimmed.is_empty()
                        && state
                            .user_playlists
                            .iter()
                            .any(|p| p.name.trim().eq_ignore_ascii_case(&trimmed));
                    let can_create = !trimmed.is_empty() && !is_duplicate;

                    if !trimmed.is_empty() {
                        ctx.data_mut(|d| d.insert_temp(empty_err_id, false));
                    }
                    let show_empty_err =
                        ctx.data(|d| d.get_temp::<bool>(empty_err_id).unwrap_or(false));

                    // ===== Inline Helper / Validation + Monospace Counter Row =====
                    ui.add_space(4.0);
                    let (meta_r, _) = ui.allocate_exact_size(vec2(inner_w, 18.0), Sense::hover());
                    let (msg, msg_color) = if is_duplicate {
                        (
                            state.t("已存在同名本地歌单", "Playlist name already exists"),
                            theme.error,
                        )
                    } else if show_empty_err && trimmed.is_empty() {
                        (
                            state.t("请输入歌单名称", "Please enter a playlist name"),
                            theme.error,
                        )
                    } else {
                        (
                            state.t("快捷灵感", "Quick ideas"),
                            theme.on_surface_variant.gamma_multiply(0.76),
                        )
                    };
                    ui.painter().text(
                        pos2(meta_r.left() + 2.0, meta_r.center().y),
                        Align2::LEFT_CENTER,
                        msg,
                        font_regular(11.6),
                        msg_color,
                    );
                    let cnt_color = if is_duplicate || char_count >= MAX_PLAYLIST_NAME_CHARS {
                        theme.error
                    } else if !trimmed.is_empty() {
                        theme.primary
                    } else {
                        theme.on_surface_variant.gamma_multiply(0.68)
                    };
                    ui.painter().text(
                        pos2(meta_r.right() - 2.0, meta_r.center().y),
                        Align2::RIGHT_CENTER,
                        format!("{char_count} / {MAX_PLAYLIST_NAME_CHARS}"),
                        egui::FontId::monospace(11.2),
                        cnt_color,
                    );

                    // ===== Compact Single-Row Quick-Pick Preset Chips =====
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                        for (i, preset) in presets.iter().enumerate() {
                            let active = trimmed.as_str() == *preset;
                            let fg = if active {
                                theme.on_secondary_container
                            } else {
                                theme.on_surface_variant
                            };
                            let bg = if active {
                                theme.secondary_container
                            } else {
                                theme.surface_container_highest
                            };
                            let g = ui.painter().layout_no_wrap(
                                (*preset).to_string(),
                                font_medium(11.6),
                                fg,
                            );
                            let chip_w = g.size().x + 16.0;
                            let (cr, cresp) =
                                ui.allocate_exact_size(vec2(chip_w, 27.0), Sense::click());
                            let csc = animate_spring(
                                ctx,
                                Id::unique(("create_pl_preset_sc", i)),
                                if cresp.is_pointer_button_down_on() {
                                    0.93
                                } else {
                                    1.0
                                },
                                SpringSpec::FAST_SPATIAL,
                            );
                            let cdraw = Rect::from_center_size(cr.center(), cr.size() * csc);
                            ui.painter().rect_filled(cdraw, CornerRadius::same(13), bg);
                            paint_medium_text(
                                ui.painter(),
                                cdraw.center(),
                                Align2::CENTER_CENTER,
                                preset,
                                11.6,
                                fg,
                            );
                            if cresp.clicked() {
                                state.new_playlist_name = (*preset).to_string();
                                ctx.data_mut(|d| d.insert_temp(empty_err_id, false));
                                queue_ime_sync_text(ctx, preset);
                            }
                        }
                    });

                    ui.add_space(12.0);

                    // ===== Balanced Two-Button MD3E Action Row (Cancel | Create) =====
                    let gap = 10.0;
                    let cancel_w = ((inner_w - gap) * 0.42).max(88.0);
                    let create_w = (inner_w - gap - cancel_w).max(110.0);
                    let (btn_row, _) = ui.allocate_exact_size(vec2(inner_w, 44.0), Sense::hover());

                    let cancel_r = Rect::from_min_size(btn_row.min, vec2(cancel_w, 44.0));
                    let cancel_resp =
                        ui.interact(cancel_r, Id::unique("create_pl_cancel"), Sense::click());
                    let cancel_sc = animate_spring(
                        ctx,
                        Id::unique("create_pl_cancel_sc"),
                        if cancel_resp.is_pointer_button_down_on() {
                            0.94
                        } else {
                            1.0
                        },
                        SpringSpec::FAST_SPATIAL,
                    );
                    let cancel_draw =
                        Rect::from_center_size(cancel_r.center(), cancel_r.size() * cancel_sc);
                    ui.painter().rect_filled(
                        cancel_draw,
                        CornerRadius::same(22),
                        theme.surface_container_highest,
                    );
                    paint_medium_text(
                        ui.painter(),
                        cancel_draw.center(),
                        Align2::CENTER_CENTER,
                        &cancel_lbl,
                        14.0,
                        theme.on_surface_variant,
                    );
                    if cancel_resp.clicked() {
                        dismissed = true;
                    }

                    let create_r = Rect::from_min_size(
                        pos2(cancel_r.right() + gap, btn_row.top()),
                        vec2(create_w, 44.0),
                    );
                    let create_resp =
                        ui.interact(create_r, Id::unique("create_pl_confirm"), Sense::click());
                    let create_sc = animate_spring(
                        ctx,
                        Id::unique("create_pl_confirm_sc"),
                        if can_create && create_resp.is_pointer_button_down_on() {
                            0.94
                        } else {
                            1.0
                        },
                        SpringSpec::FAST_SPATIAL,
                    );
                    let create_draw =
                        Rect::from_center_size(create_r.center(), create_r.size() * create_sc);
                    let (c_bg, c_fg) = if can_create {
                        (theme.primary, theme.on_primary)
                    } else {
                        (
                            theme.surface_container_high,
                            theme.on_surface_variant.gamma_multiply(0.45),
                        )
                    };
                    ui.painter()
                        .rect_filled(create_draw, CornerRadius::same(22), c_bg);

                    let lbl_g = ui.painter().layout_no_wrap(
                        create_lbl.clone(),
                        crate::ui::theme::font_bold(14.2),
                        c_fg,
                    );
                    let total_w = 18.0 + lbl_g.size().x;
                    let start_x = create_draw.center().x - total_w * 0.5;
                    paint_icon(
                        ui.painter(),
                        pos2(start_x + 6.5, create_draw.center().y),
                        14.5 * create_sc,
                        Icon::Check,
                        c_fg,
                    );
                    paint_bold_text(
                        ui.painter(),
                        pos2(start_x + 18.0, create_draw.center().y),
                        Align2::LEFT_CENTER,
                        &create_lbl,
                        14.2,
                        c_fg,
                    );

                    if submitted || create_resp.clicked() {
                        if can_create {
                            do_create = true;
                        } else if trimmed.is_empty() {
                            ctx.data_mut(|d| d.insert_temp(empty_err_id, true));
                        }
                    }
                });
        });
    ctx.move_to_top(egui::LayerId::new(egui::Order::Foreground, card_id));

    let measured_rect = card_resp.response.rect;
    ctx.data_mut(|d| {
        d.insert_temp(height_id, measured_rect.height().max(200.0));
        d.insert_temp(create_playlist_dialog_rect_id(), measured_rect);
    });

    if do_create {
        let trimmed_name = state.new_playlist_name.trim().to_string();
        if let Some(new_pl_id) = state.create_user_playlist(trimmed_name.clone()) {
            if let Some(track) = state.add_to_playlist_target.take() {
                state.add_track_to_playlist_silent(&new_pl_id, &track);
                let msg = if state.is_zh() {
                    format!("已创建「{trimmed_name}」并加入歌曲")
                } else {
                    format!("Created \"{trimmed_name}\" & added track")
                };
                state.show_toast(msg);
            } else {
                let msg = if state.is_zh() {
                    format!("已创建歌单「{trimmed_name}」")
                } else {
                    format!("Created playlist \"{trimmed_name}\"")
                };
                state.show_toast(msg);
            }
        }
        state.new_playlist_name.clear();
        if let Some(eid) = edit_id_opt {
            ctx.memory_mut(|m| m.surrender_focus(eid));
        }
        state.close_create_playlist_dialog();
    } else if dismissed {
        if let Some(eid) = edit_id_opt {
            ctx.memory_mut(|m| m.surrender_focus(eid));
        }
        state.close_create_playlist_dialog();
    }
}

pub fn show_add_online_source_dialog(
    ctx: &egui::Context,
    state: &mut BusicState,
    theme: &BusicTheme,
) {
    let title = state.t("添加扩展音源", "Add Online Source").to_string();
    let name_hint = state
        .t("音源名称（如 我的电台）", "Source name")
        .to_string();
    let direct_lbl = state.t("直链音频", "Direct").to_string();
    let add_lbl = state.t("添加并加载", "Add & Load").to_string();
    let dismissed = modal_bottom_sheet(
        ctx,
        "add_online_source_sheet",
        &title,
        0.62,
        theme,
        state.insets.bottom,
        |ui| {
            m3e_text_field(
                ui,
                &mut state.new_source_name,
                &name_hint,
                Some(Icon::MusicNote),
                theme,
            );
            ui.add_space(8.0);
            m3e_text_field(
                ui,
                &mut state.new_source_url,
                "https://...",
                Some(Icon::Cloud),
                theme,
            );
            ui.add_space(12.0);
            if let Some(kind) = connected_button_group(
                ui,
                "add_src_kind",
                &[
                    (OnlineSourceKind::DirectAudio, direct_lbl.as_str()),
                    (OnlineSourceKind::PlaylistM3u, "M3U / M3U8"),
                    (OnlineSourceKind::JsonFeed, "JSON Feed"),
                ],
                state.new_source_kind,
                theme,
            ) {
                state.new_source_kind = kind;
            }
            ui.add_space(14.0);
            if filled_pill_button(ui, &add_lbl, None, theme.primary, theme.on_primary).clicked() {
                let name = state.new_source_name.clone();
                let url = state.new_source_url.clone();
                let kind = state.new_source_kind;
                state.add_online_source(name, url, kind);
                state.show_add_online_source_dialog = false;
            }
        },
    );
    if dismissed {
        state.show_add_online_source_dialog = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::{SafeInsets, desktop::DesktopPlatform};
    use crate::ui::components::{ime_bottom_id, top_inset_id};

    #[test]
    fn create_playlist_dialog_and_modal_sheet_stay_above_soft_keyboard() {
        let ctx = egui::Context::default();
        let theme = BusicTheme::for_mode(false);
        let mut state = BusicState::new(DesktopPlatform::new());
        state.insets = SafeInsets {
            top: 38.0,
            bottom: 340.0,
            left: 0.0,
            right: 0.0,
            ime_bottom: 340.0,
        };
        state.open_create_playlist_dialog();

        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(412.0, 915.0));
        let keyboard_top = screen.bottom() - state.insets.ime_bottom;

        let mut sheet_rect = Rect::NOTHING;
        for step in 0..4 {
            let mut input = egui::RawInput::default();
            input.screen_rect = Some(screen);
            input.time = Some(step as f64 * 0.05);
            let mut out = ctx.run_ui(input, |ui| {
                let c = ui.ctx();
                c.data_mut(|d| {
                    d.insert_temp(ime_bottom_id(), state.insets.ime_bottom);
                    d.insert_temp(top_inset_id(), state.insets.top);
                });
                let _ = modal_bottom_sheet(
                    c,
                    "test_ime_sheet",
                    "Test",
                    0.5,
                    &theme,
                    state.insets.bottom,
                    |ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(200.0, 44.0), Sense::hover());
                        sheet_rect = r;
                    },
                );
                show_create_playlist_dialog(c, &mut state, &theme);
            });
            out.textures_delta.clear();
        }

        let dialog_rect = ctx
            .data(|d| d.get_temp::<Rect>(create_playlist_dialog_rect_id()))
            .expect("create playlist dialog should record its rendered rect");

        assert!(
            dialog_rect.bottom() <= keyboard_top,
            "create playlist dialog bottom ({}) must stay above keyboard top ({keyboard_top})",
            dialog_rect.bottom()
        );
        assert!(
            dialog_rect.top() >= state.insets.top,
            "create playlist dialog top ({}) must stay below status bar ({})",
            dialog_rect.top(),
            state.insets.top
        );
        assert!(
            sheet_rect.bottom() <= keyboard_top,
            "modal_bottom_sheet content bottom ({}) must stay above keyboard top ({keyboard_top})",
            sheet_rect.bottom()
        );
    }
}
