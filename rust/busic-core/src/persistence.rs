use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::i18n::AppLanguageOption;
use crate::model::*;

pub const MAX_PERSISTED_QUEUE_SIZE: usize = 200;

pub fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PersistedPlaybackState {
    pub queue: Vec<AudioTrack>,
    pub current_index: isize,
    pub current_track_id: Option<String>,
    pub position_ms: i64,
    pub play_mode: PlayMode,
    pub updated_at_ms: i64,
}

impl PersistedPlaybackState {
    pub fn current_track(&self) -> Option<&AudioTrack> {
        if self.current_index >= 0 {
            if let Some(t) = self.queue.get(self.current_index as usize) {
                return Some(t);
            }
        }
        self.current_track_id
            .as_deref()
            .and_then(|id| self.queue.iter().find(|t| t.id == id))
    }
}

pub fn slice_queue_around_current(
    queue: &[AudioTrack],
    current_index: isize,
    max_size: usize,
) -> (Vec<AudioTrack>, isize) {
    if queue.is_empty() || max_size == 0 {
        return (Vec::new(), -1);
    }
    let safe_index = current_index.clamp(0, (queue.len() - 1) as isize) as usize;
    if queue.len() <= max_size {
        return (queue.to_vec(), safe_index as isize);
    }
    let half = max_size / 2;
    let start = safe_index.saturating_sub(half).min(queue.len() - max_size);
    let end_exclusive = (start + max_size).min(queue.len());
    (
        queue[start..end_exclusive].to_vec(),
        (safe_index - start) as isize,
    )
}

pub fn clamp_restored_position_ms(position_ms: i64, duration_ms: i64) -> i64 {
    if position_ms <= 0 {
        return 0;
    }
    if duration_ms > 0 {
        let near_end_threshold = (duration_ms - 1500).max(0);
        if position_ms >= near_end_threshold {
            return 0;
        }
        return position_ms.clamp(0, duration_ms);
    }
    position_ms
}

#[derive(Debug, Clone, Default)]
pub struct PersistedBusicData {
    pub favorite_track_ids: HashSet<String>,
    pub recent_track_ids: Vec<String>,
    pub playlists: Vec<UserPlaylist>,
    pub online_sources: Vec<OnlineSourceConfig>,
    pub online_tracks: Vec<AudioTrack>,
    pub play_mode: PlayMode,
    pub settings: PlaybackSettings,
    pub language: AppLanguageOption,
    pub last_track_id: Option<String>,
    pub netease_cookies: HashMap<String, String>,
    pub netease_account: Option<NeteaseAccount>,
    pub netease_playlists: Vec<NeteasePlaylistMeta>,
    pub netease_daily_songs: Vec<AudioTrack>,
    pub netease_liked_song_ids: HashSet<i64>,
    pub netease_recommend_playlists: Vec<NeteasePlaylistMeta>,
    pub netease_home_albums: Vec<NeteaseAlbumMeta>,
    pub netease_public_picks: Vec<AudioTrack>,
    pub netease_playlist_tracks: HashMap<i64, Vec<AudioTrack>>,
    pub netease_cached_tracks: Vec<AudioTrack>,
    pub qq_music_cached_tracks: Vec<AudioTrack>,
    pub netease_library_tracks: Vec<AudioTrack>,
    pub lyric_offsets_ms: HashMap<String, i64>,
    pub manual_lyric_bindings: HashMap<String, LyricBinding>,
    pub has_completed_onboarding: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedPlaybackJson {
    #[serde(default = "default_version")]
    version: i32,
    #[serde(default)]
    current_index: isize,
    #[serde(default)]
    current_track_id: String,
    #[serde(default)]
    position_ms: i64,
    #[serde(default)]
    play_mode: PlayMode,
    #[serde(default)]
    updated_at_ms: i64,
    #[serde(default)]
    queue: Vec<AudioTrack>,
}

fn default_version() -> i32 {
    1
}

pub struct BusicPersistence {
    state_file: PathBuf,
    playback_file: PathBuf,
    qq_session_file: PathBuf,
    state_lock: Mutex<()>,
    playback_lock: Mutex<()>,
    qq_lock: Mutex<()>,
}

impl BusicPersistence {
    pub fn new(files_dir: impl AsRef<Path>) -> Self {
        let dir = files_dir.as_ref().to_path_buf();
        Self {
            state_file: dir.join("busic_state.json"),
            playback_file: dir.join("busic_playback.json"),
            qq_session_file: dir.join("qq_music_session.json"),
            state_lock: Mutex::new(()),
            playback_lock: Mutex::new(()),
            qq_lock: Mutex::new(()),
        }
    }

    pub fn load(&self) -> PersistedBusicData {
        let _guard = self.state_lock.lock().unwrap_or_else(|e| e.into_inner());
        let Ok(raw) = fs::read_to_string(&self.state_file) else {
            return PersistedBusicData::default();
        };
        let Ok(root) = serde_json::from_str::<Value>(&raw) else {
            return PersistedBusicData::default();
        };
        parse_persisted_state_json(&root)
    }

    pub fn save(&self, data: &PersistedBusicData) -> Result<(), String> {
        let _guard = self.state_lock.lock().unwrap_or_else(|e| e.into_inner());
        let json = serialize_persisted_state_json(data);
        let serialized = serde_json::to_string(&json).map_err(|e| e.to_string())?;
        write_atomically(&self.state_file, &serialized)
    }

    pub fn load_last_playback(&self) -> Option<PersistedPlaybackState> {
        let _guard = self.playback_lock.lock().unwrap_or_else(|e| e.into_inner());
        let raw = fs::read_to_string(&self.playback_file).ok()?;
        let parsed: PersistedPlaybackJson = serde_json::from_str(&raw).ok()?;
        if parsed.queue.is_empty() {
            return None;
        }
        let saved_track_id = if parsed.current_track_id.trim().is_empty() {
            None
        } else {
            Some(parsed.current_track_id.clone())
        };
        let raw_idx = parsed.current_index;
        let last = (parsed.queue.len() - 1) as isize;
        let resolved_index = if raw_idx >= 0
            && (raw_idx as usize) < parsed.queue.len()
            && saved_track_id
                .as_deref()
                .is_none_or(|id| parsed.queue[raw_idx as usize].id == id)
        {
            raw_idx
        } else if let Some(id) = saved_track_id.as_deref() {
            parsed
                .queue
                .iter()
                .position(|t| t.id == id)
                .map(|i| i as isize)
                .unwrap_or_else(|| raw_idx.clamp(0, last))
        } else {
            raw_idx.clamp(0, last)
        };
        let resolved_id = parsed.queue[resolved_index as usize].id.clone();
        Some(PersistedPlaybackState {
            queue: parsed.queue,
            current_index: resolved_index,
            current_track_id: Some(resolved_id),
            position_ms: parsed.position_ms.max(0),
            play_mode: parsed.play_mode,
            updated_at_ms: parsed.updated_at_ms,
        })
    }

    pub fn save_last_playback(&self, state: &PersistedPlaybackState) -> Result<(), String> {
        let _guard = self.playback_lock.lock().unwrap_or_else(|e| e.into_inner());
        if state.queue.is_empty() {
            let _ = fs::remove_file(&self.playback_file);
            return Ok(());
        }
        let raw_idx =
            if state.current_index >= 0 && (state.current_index as usize) < state.queue.len() {
                state.current_index
            } else if let Some(id) = state.current_track_id.as_deref() {
                state
                    .queue
                    .iter()
                    .position(|t| t.id == id)
                    .map(|i| i as isize)
                    .unwrap_or(0)
            } else {
                0
            };
        let (sliced_queue, sliced_index) =
            slice_queue_around_current(&state.queue, raw_idx, MAX_PERSISTED_QUEUE_SIZE);
        if sliced_queue.is_empty()
            || sliced_index < 0
            || (sliced_index as usize) >= sliced_queue.len()
        {
            let _ = fs::remove_file(&self.playback_file);
            return Ok(());
        }
        let current_track_id = sliced_queue[sliced_index as usize].id.clone();
        let payload = PersistedPlaybackJson {
            version: 1,
            current_index: sliced_index,
            current_track_id,
            position_ms: state.position_ms.max(0),
            play_mode: state.play_mode,
            updated_at_ms: if state.updated_at_ms > 0 {
                state.updated_at_ms
            } else {
                now_epoch_ms()
            },
            queue: sliced_queue,
        };
        let serialized = serde_json::to_string(&payload).map_err(|e| e.to_string())?;
        write_atomically(&self.playback_file, &serialized)
    }

    pub fn load_qq_session(&self) -> Option<QqMusicSession> {
        let _guard = self.qq_lock.lock().unwrap_or_else(|e| e.into_inner());
        let raw = fs::read_to_string(&self.qq_session_file).ok()?;
        let session: QqMusicSession = serde_json::from_str(&raw).ok()?;
        if let Some(exp) = session.expires_at_ms {
            if exp > 0 && exp <= now_epoch_ms() {
                let _ = fs::remove_file(&self.qq_session_file);
                return None;
            }
        }
        Some(session)
    }

    pub fn save_qq_session(&self, session: &QqMusicSession) -> Result<(), String> {
        let _guard = self.qq_lock.lock().unwrap_or_else(|e| e.into_inner());
        let serialized = serde_json::to_string(session).map_err(|e| e.to_string())?;
        write_atomically(&self.qq_session_file, &serialized)
    }

    pub fn clear_qq_session(&self) -> Result<(), String> {
        let _guard = self.qq_lock.lock().unwrap_or_else(|e| e.into_inner());
        if self.qq_session_file.exists() {
            fs::remove_file(&self.qq_session_file).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

pub fn write_atomically(dest: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = dest.with_extension("json.tmp");
    fs::write(&tmp, content.as_bytes()).map_err(|e| e.to_string())?;
    if fs::rename(&tmp, dest).is_err() {
        let _ = fs::remove_file(dest);
        if fs::rename(&tmp, dest).is_err() {
            fs::copy(&tmp, dest).map_err(|e| e.to_string())?;
            let _ = fs::remove_file(&tmp);
        }
    }
    Ok(())
}

fn parse_persisted_state_json(root: &Value) -> PersistedBusicData {
    let favorites: HashSet<String> = root
        .get("favorites")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default();

    let recents: Vec<String> = root
        .get("recents")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default();

    let playlists: Vec<UserPlaylist> = root
        .get("playlists")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();

    let online_sources: Vec<OnlineSourceConfig> = root
        .get("onlineSources")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();

    let online_tracks: Vec<AudioTrack> = root
        .get("onlineTracks")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();

    let play_mode: PlayMode = root
        .get("playMode")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();

    let language: AppLanguageOption = root
        .get("language")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();

    let settings = root
        .get("settings")
        .map(parse_settings_compat)
        .unwrap_or_default();

    let netease_cookies: HashMap<String, String> = root
        .get("neteaseCookies")
        .and_then(Value::as_object)
        .map(|obj| {
            obj.iter()
                .filter_map(|(k, v)| {
                    let s = v.as_str()?.to_string();
                    if !k.is_empty() && !s.is_empty() {
                        Some((k.clone(), s))
                    } else {
                        None
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let netease_account: Option<NeteaseAccount> = root
        .get("neteaseAccount")
        .and_then(|v| serde_json::from_value::<NeteaseAccount>(v.clone()).ok())
        .filter(|a| a.user_id > 0 && !a.nickname.trim().is_empty());

    let netease_playlists: Vec<NeteasePlaylistMeta> = root
        .get("neteasePlaylists")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();

    let netease_daily_songs =
        parse_tracks_array(root.get("neteaseDailySongs"), TrackSource::Netease);
    let netease_liked_song_ids: HashSet<i64> = root
        .get("neteaseLikedSongIds")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_i64)
                .filter(|&id| id > 0)
                .collect()
        })
        .unwrap_or_default();
    let netease_recommend_playlists: Vec<NeteasePlaylistMeta> = root
        .get("neteaseRecommendPlaylists")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let netease_home_albums: Vec<NeteaseAlbumMeta> = root
        .get("neteaseHomeAlbums")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let netease_public_picks =
        parse_tracks_array(root.get("neteasePublicPicks"), TrackSource::Netease);

    let netease_playlist_tracks: HashMap<i64, Vec<AudioTrack>> = root
        .get("neteasePlaylistTracks")
        .and_then(Value::as_object)
        .map(|obj| {
            obj.iter()
                .filter_map(|(k, v)| {
                    let pl_id = k.parse::<i64>().ok()?;
                    let list = parse_tracks_array(Some(v), TrackSource::Netease);
                    if list.is_empty() {
                        None
                    } else {
                        Some((pl_id, list))
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let netease_cached_tracks =
        parse_tracks_array(root.get("neteaseCachedTracks"), TrackSource::Netease);
    let qq_music_cached_tracks =
        parse_tracks_array(root.get("qqMusicCachedTracks"), TrackSource::QqMusic);
    let netease_library_tracks =
        parse_tracks_array(root.get("neteaseLibraryTracks"), TrackSource::Netease);

    let lyric_offsets_ms: HashMap<String, i64> = root
        .get("lyricOffsetsMs")
        .and_then(Value::as_object)
        .map(|obj| {
            obj.iter()
                .filter_map(|(k, v)| {
                    let ms = v.as_i64()?;
                    if !k.is_empty() && ms != 0 {
                        Some((k.clone(), ms))
                    } else {
                        None
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let manual_lyric_bindings: HashMap<String, LyricBinding> = root
        .get("manualLyricBindings")
        .and_then(Value::as_object)
        .map(|obj| {
            obj.iter()
                .filter_map(|(k, v)| {
                    if k.is_empty() {
                        return None;
                    }
                    if let Some(id) = v.as_i64().filter(|&id| id > 0) {
                        Some((
                            k.clone(),
                            LyricBinding {
                                source: TrackSource::Netease,
                                song_id: id,
                            },
                        ))
                    } else if let Some(b_obj) = v.as_object() {
                        let song_id = b_obj
                            .get("songId")
                            .and_then(Value::as_i64)
                            .filter(|&id| id > 0)?;
                        let source = b_obj
                            .get("source")
                            .and_then(|s| serde_json::from_value(s.clone()).ok())
                            .unwrap_or(TrackSource::Netease);
                        Some((k.clone(), LyricBinding { source, song_id }))
                    } else {
                        None
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let last_track_id = root
        .get("lastTrackId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    let has_completed_onboarding =
        if let Some(v) = root.get("hasCompletedOnboarding").and_then(Value::as_bool) {
            v
        } else {
            !favorites.is_empty()
                || !recents.is_empty()
                || !playlists.is_empty()
                || !online_sources.is_empty()
                || netease_account.is_some()
                || last_track_id.is_some()
        };

    PersistedBusicData {
        favorite_track_ids: favorites,
        recent_track_ids: recents,
        playlists,
        online_sources,
        online_tracks,
        play_mode,
        settings,
        language,
        last_track_id,
        netease_cookies,
        netease_account,
        netease_playlists,
        netease_daily_songs,
        netease_liked_song_ids,
        netease_recommend_playlists,
        netease_home_albums,
        netease_public_picks,
        netease_playlist_tracks,
        netease_cached_tracks,
        qq_music_cached_tracks,
        netease_library_tracks,
        lyric_offsets_ms,
        manual_lyric_bindings,
        has_completed_onboarding,
    }
}

fn parse_settings_compat(v: &Value) -> PlaybackSettings {
    let mut s = PlaybackSettings::default();
    if let Some(b) = v.get("pauseOnNoisy").and_then(Value::as_bool) {
        s.pause_on_noisy = b;
    }
    if let Some(b) = v.get("handleAudioFocus").and_then(Value::as_bool) {
        s.handle_audio_focus = b;
    }
    if let Some(b) = v.get("seamlessTransition").and_then(Value::as_bool) {
        s.seamless_transition = b;
    }
    if let Some(q) = v
        .get("neteaseQuality")
        .and_then(|q| serde_json::from_value(q.clone()).ok())
    {
        s.netease_quality = q;
    }
    if let Some(ly) = v.get("lyrics").or_else(|| v.get("lyricsSettings")) {
        if let Ok(parsed) = serde_json::from_value::<LyricsDisplaySettings>(ly.clone()) {
            s.lyrics_settings = parsed;
        }
    }
    s
}

fn parse_tracks_array(v: Option<&Value>, default_source: TrackSource) -> Vec<AudioTrack> {
    let Some(arr) = v.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        if let Ok(mut track) = serde_json::from_value::<AudioTrack>(item.clone()) {
            if item.get("source").is_none() {
                track.source = default_source;
            }
            if !track.id.trim().is_empty() && !track.uri.trim().is_empty() {
                out.push(track);
            }
        }
    }
    out
}

fn serialize_persisted_state_json(data: &PersistedBusicData) -> Value {
    let mut playlist_tracks_map = Map::new();
    for (pl_id, tracks) in data.netease_playlist_tracks.iter().take(6) {
        if !tracks.is_empty() {
            let sliced: Vec<&AudioTrack> = tracks.iter().take(200).collect();
            playlist_tracks_map.insert(pl_id.to_string(), json!(sliced));
        }
    }
    let mut lyric_offsets_map = Map::new();
    for (k, &v) in data
        .lyric_offsets_ms
        .iter()
        .filter(|(_, v)| **v != 0)
        .take(200)
    {
        lyric_offsets_map.insert(k.clone(), json!(v));
    }
    let mut bindings_map = Map::new();
    for (k, v) in data
        .manual_lyric_bindings
        .iter()
        .filter(|(_, v)| v.song_id > 0)
        .take(200)
    {
        if v.source == TrackSource::QqMusic {
            bindings_map.insert(
                k.clone(),
                json!({ "source": "QQ_MUSIC", "songId": v.song_id }),
            );
        } else {
            bindings_map.insert(k.clone(), json!(v.song_id));
        }
    }

    let favorites: Vec<&String> = data.favorite_track_ids.iter().collect();
    let recents: Vec<&String> = data.recent_track_ids.iter().take(50).collect();
    let liked_ids: Vec<&i64> = data.netease_liked_song_ids.iter().take(2000).collect();

    json!({
        "favorites": favorites,
        "recents": recents,
        "playlists": data.playlists,
        "onlineSources": data.online_sources,
        "onlineTracks": data.online_tracks,
        "playMode": data.play_mode,
        "language": data.language,
        "settings": {
            "pauseOnNoisy": data.settings.pause_on_noisy,
            "handleAudioFocus": data.settings.handle_audio_focus,
            "seamlessTransition": data.settings.seamless_transition,
            "neteaseQuality": data.settings.netease_quality,
            "lyrics": data.settings.lyrics_settings,
        },
        "lastTrackId": data.last_track_id.as_deref().unwrap_or(""),
        "neteaseCookies": data.netease_cookies,
        "neteaseAccount": data.netease_account,
        "neteasePlaylists": data.netease_playlists,
        "neteaseDailySongs": data.netease_daily_songs.iter().take(60).collect::<Vec<_>>(),
        "neteaseLikedSongIds": liked_ids,
        "neteaseRecommendPlaylists": data.netease_recommend_playlists.iter().take(16).collect::<Vec<_>>(),
        "neteaseHomeAlbums": data.netease_home_albums.iter().take(16).collect::<Vec<_>>(),
        "neteasePublicPicks": data.netease_public_picks.iter().take(30).collect::<Vec<_>>(),
        "neteasePlaylistTracks": playlist_tracks_map,
        "neteaseCachedTracks": data.netease_cached_tracks.iter().take(1000).collect::<Vec<_>>(),
        "qqMusicCachedTracks": data.qq_music_cached_tracks.iter().take(1000).collect::<Vec<_>>(),
        "neteaseLibraryTracks": data.netease_library_tracks.iter().take(250).collect::<Vec<_>>(),
        "lyricOffsetsMs": lyric_offsets_map,
        "manualLyricBindings": bindings_map,
        "hasCompletedOnboarding": data.has_completed_onboarding,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_track(index: usize, source: TrackSource) -> AudioTrack {
        AudioTrack {
            id: format!("track_{index}"),
            title: format!("Song {index}"),
            artist: format!("Artist {index}"),
            album: format!("Album {index}"),
            uri: match source {
                TrackSource::Local => format!("file:///sdcard/Music/song_{index}.flac"),
                TrackSource::Online => format!("https://example.com/song_{index}.mp3"),
                TrackSource::Netease => format!("netease://song/{}", 10000 + index),
                TrackSource::QqMusic => format!("qqmusic://song/test{index}"),
            },
            album_art_uri: None,
            duration_ms: 240_000,
            folder_name: String::new(),
            folder_path: String::new(),
            format_badge: "FLAC".to_string(),
            is_lossless: true,
            is_hi_res: false,
            source,
            source_id: None,
            netease_song_id: if source == TrackSource::Netease {
                Some(10000 + index as i64)
            } else {
                None
            },
            date_added_sec: 0,
            file_path: None,
        }
    }

    #[test]
    fn slice_queue_around_current_keeps_small_queue_intact() {
        let tracks: Vec<_> = (0..24).map(|i| fake_track(i, TrackSource::Local)).collect();
        let (sliced, idx) = slice_queue_around_current(&tracks, 7, 200);
        assert_eq!(sliced.len(), 24);
        assert_eq!(idx, 7);
        assert_eq!(sliced[idx as usize].id, "track_7");
    }

    #[test]
    fn slice_queue_around_current_centers_window_around_deep_index() {
        let tracks: Vec<_> = (0..500)
            .map(|i| fake_track(i, TrackSource::Local))
            .collect();
        let (sliced, idx) = slice_queue_around_current(&tracks, 350, 200);
        assert_eq!(sliced.len(), 200);
        assert_eq!(idx, 100);
        assert_eq!(sliced[idx as usize].id, "track_350");
        assert_eq!(sliced.first().unwrap().id, "track_250");
        assert_eq!(sliced.last().unwrap().id, "track_449");
    }

    #[test]
    fn slice_queue_around_current_clamps_at_tail_of_large_queue() {
        let tracks: Vec<_> = (0..500)
            .map(|i| fake_track(i, TrackSource::Local))
            .collect();
        let (sliced, idx) = slice_queue_around_current(&tracks, 495, 200);
        assert_eq!(sliced.len(), 200);
        assert_eq!(idx, 195);
        assert_eq!(sliced[idx as usize].id, "track_495");
        assert_eq!(sliced.first().unwrap().id, "track_300");
        assert_eq!(sliced.last().unwrap().id, "track_499");
    }

    #[test]
    fn slice_queue_around_current_handles_empty_queue() {
        let (sliced, idx) = slice_queue_around_current(&[], 0, 200);
        assert!(sliced.is_empty());
        assert_eq!(idx, -1);
    }

    #[test]
    fn clamp_restored_position_ms_clamps_and_resets_near_end() {
        assert_eq!(clamp_restored_position_ms(-500, 200_000), 0);
        assert_eq!(clamp_restored_position_ms(0, 200_000), 0);
        assert_eq!(clamp_restored_position_ms(45_123, 200_000), 45_123);
        assert_eq!(clamp_restored_position_ms(198_600, 200_000), 0);
        assert_eq!(clamp_restored_position_ms(250_000, 200_000), 0);
        assert_eq!(clamp_restored_position_ms(33_000, 0), 33_000);
    }

    #[test]
    fn persisted_playback_state_resolves_current_track_by_index_or_id() {
        let tracks = vec![
            fake_track(0, TrackSource::Local),
            fake_track(1, TrackSource::Netease),
            fake_track(2, TrackSource::Local),
        ];
        let by_index = PersistedPlaybackState {
            queue: tracks.clone(),
            current_index: 1,
            current_track_id: Some("track_1".to_string()),
            position_ms: 12_000,
            play_mode: PlayMode::Shuffle,
            updated_at_ms: 0,
        };
        assert_eq!(by_index.current_track().unwrap().id, "track_1");

        let by_id_fallback = PersistedPlaybackState {
            queue: tracks,
            current_index: 99,
            current_track_id: Some("track_2".to_string()),
            position_ms: 0,
            play_mode: PlayMode::Order,
            updated_at_ms: 0,
        };
        assert_eq!(by_id_fallback.current_track().unwrap().id, "track_2");
        assert!(PersistedPlaybackState::default().current_track().is_none());
    }

    #[test]
    fn user_playlist_round_trips_mixed_cloud_tracks_and_legacy_json() {
        let dir =
            std::env::temp_dir().join(format!("busic_persist_pl_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = BusicPersistence::new(&dir);

        let ncm_track = fake_track(1, TrackSource::Netease);
        let qq_track = fake_track(2, TrackSource::QqMusic);
        let pl = UserPlaylist {
            id: "pl_mix".to_string(),
            name: "Mixed".to_string(),
            track_ids: vec![qq_track.id.clone(), ncm_track.id.clone()],
            tracks: vec![qq_track.clone(), ncm_track.clone()],
            created_at_ms: 42,
        };
        let data = PersistedBusicData {
            playlists: vec![pl],
            netease_cached_tracks: vec![ncm_track.clone()],
            qq_music_cached_tracks: vec![qq_track.clone()],
            ..Default::default()
        };
        store.save(&data).expect("save should succeed");

        let loaded = store.load();
        assert_eq!(loaded.playlists.len(), 1);
        assert_eq!(loaded.playlists[0].track_ids.len(), 2);
        assert_eq!(loaded.playlists[0].tracks.len(), 2);
        assert_eq!(loaded.playlists[0].tracks[0].source, TrackSource::QqMusic);
        assert_eq!(loaded.playlists[0].tracks[1].source, TrackSource::Netease);
        assert_eq!(loaded.netease_cached_tracks.len(), 1);
        assert_eq!(loaded.qq_music_cached_tracks.len(), 1);

        // Legacy playlist JSON without `tracks` field must still deserialize cleanly
        let legacy: UserPlaylist = serde_json::from_str(
            r#"{"id":"pl_old","name":"Old","trackIds":["qq_abc","ncm_123"],"createdAtMs":1}"#,
        )
        .expect("legacy UserPlaylist must deserialize");
        assert_eq!(legacy.track_ids, vec!["qq_abc", "ncm_123"]);
        assert!(legacy.tracks.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
