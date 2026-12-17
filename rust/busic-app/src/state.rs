use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use busic_audio::{
    AutoMixModelLoaders, BusicAudioEngine, ContentOpener, EngineEvent, LiveStemController,
    ModelBytesLoader, PlaybackSnapshot, TransitionInfo,
};
use busic_core::i18n::{AppLanguageOption, Lang};
use busic_core::lyrics::LyricsRepository;
use busic_core::lyrics::embedded::read_embedded_lyrics;
use busic_core::model::{
    AlbumGroup, ArtworkPalette, AudioTrack, BusicBottomTab, FolderGroup, LibrarySubTab,
    LyricBinding, LyricSecondaryMode, Md3ColorSeed, NeteaseAccount, NeteaseAlbumMeta,
    NeteasePlaylistMeta, NeteaseQuality, OnlineSourceConfig, OnlineSourceKind, ParsedLyrics,
    PlaybackSettings, QqMusicLoginMethod, QqMusicPlaylist, QqMusicSession, SleepTimerOption,
    SleepTimerState, StemEngineStatus, StemSeparationConfig, ThemeColorSource, ThemeMode,
    TrackSortOrder, TrackSource, UserPlaylist,
};
use busic_core::online::direct::fetch_online_source;
use busic_core::online::netease::{NeteaseClient, NeteaseQrState};
use busic_core::online::qqmusic::{self, QqMusicQrCheck, QqMusicQrCode};
use busic_core::online::{DefaultOnlineLyricsProvider, search_online_songs};
use busic_core::persistence::{
    BusicPersistence, PersistedBusicData, PersistedPlaybackState, clamp_restored_position_ms,
};
use busic_core::qr::{generate_qr_image, normalize_remote_qr_image};
use egui::{Color32, Context, Pos2, Rect, TextureHandle};

use crate::artwork::ArtworkCache;
use crate::platform::{
    MediaNotificationState, PermissionKind, PlatformEvent, SafeInsets, SharedPlatform,
    SystemDynamicPalette, drain_platform_events,
};
use crate::ui::components::{
    ImeFrameEvents, ime_bottom_id, ime_events_id, ime_visible_id, top_inset_id,
};
use crate::ui::icons::Icon;
use crate::ui::theme::{BusicTheme, FluidBackgroundPalette};

#[derive(Debug, Clone, PartialEq)]
pub enum Route {
    Root,
    LocalMusic,
    Favorites,
    Recent,
    AlbumDetail {
        title: String,
        artist: String,
        tracks: Vec<AudioTrack>,
        cover_uri: Option<String>,
    },
    FolderDetail {
        name: String,
        path: String,
    },
    LocalFolders,
    UserPlaylistDetail(String),
    OnlineSources,
    Search,
    Settings,
    About,
    OpenSourceLicenses,
    NeteaseHub,
    NeteaseDaily,
    NeteasePlaylistDetail(NeteasePlaylistMeta),
    NeteaseAlbumDetail(NeteaseAlbumMeta),
    QqMusicLibrary,
}

#[derive(Debug, Clone)]
pub struct SharedArtworkHero {
    /// Exact unpressed resting card/artwork rect (used as the exact return-landing target).
    pub rect: Rect,
    /// Visual rect at the click frame (used as the smooth forward-launch start).
    pub launch_rect: Rect,
    pub radius: f32,
    pub cover_url: Option<String>,
    pub track_uri: Option<String>,
    pub file_path: Option<String>,
    pub palette: ArtworkPalette,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SharedBadgeShape {
    Scallop8,
    Cookie4,
    Squircle,
    Circle,
}

#[derive(Debug, Clone)]
pub struct SharedBadgeHero {
    /// Exact resting badge center inside the unpressed card.
    pub center: Pos2,
    pub radius: f32,
    pub shape: SharedBadgeShape,
    pub icon: Icon,
    pub bg: Color32,
    pub fg: Color32,
    pub title: String,
    /// Exact resting left-center position of the card title (prevents icon/title overlap).
    pub title_pos: Pos2,
    pub title_size: f32,
    pub title_color: Color32,
}

#[derive(Debug, Clone)]
pub struct SharedElementOrigin {
    pub card_key: String,
    /// Exact unpressed resting card rect (guarantees exact landing position on Back).
    pub card_rect: Rect,
    /// Visual rect at the click frame (may be slightly press-scaled; used on Forward start).
    pub launch_rect: Rect,
    pub corner_radius: f32,
    pub container_fill: Color32,
    pub artwork: Option<SharedArtworkHero>,
    pub badge: Option<SharedBadgeHero>,
}

/// Smoothly fades in a card's non-shared interior elements (counts, waves, buttons, scrims, etc.)
/// right after its shared container/cover lands back on Home/Mine.
#[derive(Debug, Clone)]
pub struct CardRevealFade {
    pub card_key: String,
    pub start_time: f64,
    pub duration_s: f32,
}

#[derive(Debug, Clone)]
pub struct RouteTransition {
    pub bg_route: Route,
    pub bg_visit_id: u64,
    pub fg_route: Route,
    pub fg_visit_id: u64,
    pub is_forward: bool,
    pub origin: Option<SharedElementOrigin>,
    pub start_time: Option<f64>,
    pub start_progress: f32,
    pub last_progress: f32,
    pub duration_s: f32,
    /// Destination hero artwork slot reported during foreground screen layout.
    pub dest_art_rect: Option<(Rect, f32)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NowPlayingPage {
    Cover,
    Lyrics,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NeteaseLoginTab {
    Qr,
    App,
    Cookie,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchTab {
    Local,
    Online,
}

pub enum WorkerEvent {
    LocalScanFinished(Vec<AudioTrack>),
    OnlineSourceTracks {
        source: OnlineSourceConfig,
        tracks: Vec<AudioTrack>,
        error: Option<String>,
    },
    NeteaseDiscovery {
        recommend: Vec<NeteasePlaylistMeta>,
        albums: Vec<NeteaseAlbumMeta>,
    },
    NeteaseAccountLoaded {
        account: Option<NeteaseAccount>,
        playlists: Vec<NeteasePlaylistMeta>,
        liked_ids: HashSet<i64>,
        daily: Vec<AudioTrack>,
    },
    NeteasePlaylistTracks {
        playlist_id: i64,
        tracks: Vec<AudioTrack>,
    },
    NeteasePlaylistError {
        playlist_id: i64,
        error: String,
    },
    NeteaseAlbumTracks {
        album_id: i64,
        tracks: Vec<AudioTrack>,
    },
    NeteaseAlbumError {
        album_id: i64,
        error: String,
    },
    NeteaseQrReady {
        key: String,
        url: String,
        width: usize,
        height: usize,
        rgba: Vec<u8>,
        png: Vec<u8>,
    },
    NeteaseQrPoll(NeteaseQrState),
    NeteaseCookieLoginResult(Result<NeteaseAccount, String>),
    NeteaseError(String),
    QqQrReady {
        qr: QqMusicQrCode,
        width: usize,
        height: usize,
        rgba: Vec<u8>,
        png: Vec<u8>,
    },
    QqQrPoll {
        method: QqMusicLoginMethod,
        check: QqMusicQrCheck,
    },
    QqPlaylistsLoaded {
        playlists: Vec<QqMusicPlaylist>,
        liked_ids: Vec<i64>,
    },
    QqPlaylistTracks {
        dir_id: i32,
        tracks: Vec<AudioTrack>,
    },
    QqPlaylistError {
        dir_id: i32,
        error: String,
    },
    QqActionDone(String),
    QqError(String),
    OnlineSearchDone {
        query: String,
        tracks: Vec<AudioTrack>,
    },
    LyricsLoaded {
        track_id: String,
        lyrics: Option<ParsedLyrics>,
    },
    LyricsSearchDone(Vec<AudioTrack>),
    TracksHydrated {
        requested_ids: Vec<String>,
        tracks: Vec<AudioTrack>,
    },
    Toast(String),
}

/// Wrapper around `mpsc::Sender<WorkerEvent>` that always wakes the GUI render loop
/// immediately after enqueuing a background worker result so idle sub-pages update
/// without requiring another user touch event.
#[derive(Clone)]
pub struct WorkerSender {
    inner: Sender<WorkerEvent>,
    on_send: Arc<dyn Fn() + Send + Sync>,
}

impl WorkerSender {
    pub fn new(inner: Sender<WorkerEvent>) -> Self {
        Self::with_waker(inner, Arc::new(crate::platform::request_ui_repaint))
    }

    pub fn with_waker(inner: Sender<WorkerEvent>, on_send: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self { inner, on_send }
    }

    pub fn send(&self, evt: WorkerEvent) -> Result<(), mpsc::SendError<WorkerEvent>> {
        let res = self.inner.send(evt);
        if res.is_ok() {
            (self.on_send)();
        }
        res
    }
}

pub struct NeteaseLoginUiState {
    pub tab: NeteaseLoginTab,
    pub qr_key: Option<String>,
    pub qr_url: Option<String>,
    pub qr_png: Option<Vec<u8>>,
    pub qr_texture: Option<TextureHandle>,
    pub qr_status: String,
    pub qr_loading: bool,
    pub last_poll: Instant,
    pub saved_qr_uri: Option<String>,
    pub cookie_input: String,
    pub cookie_busy: bool,
    pub error: Option<String>,
}

impl Default for NeteaseLoginUiState {
    fn default() -> Self {
        Self {
            tab: NeteaseLoginTab::Qr,
            qr_key: None,
            qr_url: None,
            qr_png: None,
            qr_texture: None,
            qr_status: String::new(),
            qr_loading: false,
            last_poll: Instant::now(),
            saved_qr_uri: None,
            cookie_input: String::new(),
            cookie_busy: false,
            error: None,
        }
    }
}

pub struct QqLoginUiState {
    pub method: QqMusicLoginMethod,
    pub qr_code: Option<QqMusicQrCode>,
    pub qr_png: Option<Vec<u8>>,
    pub qr_texture: Option<TextureHandle>,
    pub qr_status: String,
    pub qr_loading: bool,
    pub last_poll: Instant,
    pub saved_qr_uri: Option<String>,
    pub error: Option<String>,
}

impl Default for QqLoginUiState {
    fn default() -> Self {
        Self {
            method: QqMusicLoginMethod::Qq,
            qr_code: None,
            qr_png: None,
            qr_texture: None,
            qr_status: String::new(),
            qr_loading: false,
            last_poll: Instant::now(),
            saved_qr_uri: None,
            error: None,
        }
    }
}

const OPEN_NOW_PLAYING_TIMEOUT: Duration = Duration::from_secs(10);
const MEDIA_POSITION_DRIFT_THRESHOLD_MS: i64 = 350;
const MEDIA_PAUSED_POSITION_THRESHOLD_MS: i64 = 100;
const MEDIA_PLAYING_HEARTBEAT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
struct MediaSyncTracker {
    next_seq: u64,
    service_started_once: bool,
    last_snapshot_version: u64,
    last_seek_generation: u64,
    last_sync_at: Option<Instant>,
    last_key: String,
    last_is_playing: bool,
    last_is_buffering: bool,
    last_position_ms: i64,
    last_track_id: String,
    last_artwork_path: String,
    pause_on_noisy: bool,
    handle_audio_focus: bool,
}

impl MediaSyncTracker {
    fn new(pause_on_noisy: bool, handle_audio_focus: bool) -> Self {
        Self {
            next_seq: 0,
            service_started_once: false,
            last_snapshot_version: 0,
            last_seek_generation: 0,
            last_sync_at: None,
            last_key: String::new(),
            last_is_playing: false,
            last_is_buffering: false,
            last_position_ms: 0,
            last_track_id: String::new(),
            last_artwork_path: String::new(),
            pause_on_noisy,
            handle_audio_focus,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn plan_sync(
        &mut self,
        snap: &PlaybackSnapshot,
        snapshot_version: u64,
        artwork_path: String,
        audio_prefs: Option<(bool, bool)>,
        allow_start_service: bool,
        now: Instant,
    ) -> Option<MediaNotificationState> {
        if let Some((noisy, focus)) = audio_prefs {
            self.pause_on_noisy = noisy;
            self.handle_audio_focus = focus;
        }
        let track = snap.current_track.as_ref()?;
        if !allow_start_service && !self.service_started_once {
            return None;
        }
        if self.last_sync_at.is_some() && snapshot_version < self.last_snapshot_version {
            return None;
        }

        let effective_artwork_path = if !artwork_path.is_empty() {
            artwork_path
        } else if track.id == self.last_track_id {
            self.last_artwork_path.clone()
        } else {
            String::new()
        };
        let artwork_uri = track.album_art_uri.clone().unwrap_or_default();
        let duration_ms = snap.duration_ms.max(track.duration_ms).max(0);
        let position_ms = if duration_ms > 0 {
            snap.position_ms.clamp(0, duration_ms)
        } else {
            snap.position_ms.max(0)
        };
        let key = format!(
            "{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
            track.id,
            track.title,
            track.artist,
            track.album,
            duration_ms,
            snap.is_playing,
            snap.is_buffering,
            self.pause_on_noisy,
            self.handle_audio_focus,
            effective_artwork_path,
            artwork_uri,
        );

        let (position_jumped, periodic_due) = match self.last_sync_at {
            None => (true, false),
            Some(prev_at) => {
                let elapsed = now.saturating_duration_since(prev_at);
                let elapsed_ms = elapsed.as_millis() as i64;
                let jumped = if snap.is_playing && !snap.is_buffering {
                    let expected_ms = if self.last_is_playing && !self.last_is_buffering {
                        self.last_position_ms + elapsed_ms
                    } else {
                        self.last_position_ms
                    };
                    (position_ms - expected_ms).abs() >= MEDIA_POSITION_DRIFT_THRESHOLD_MS
                } else {
                    (position_ms - self.last_position_ms).abs()
                        >= MEDIA_PAUSED_POSITION_THRESHOLD_MS
                };
                let periodic =
                    snap.is_playing && !snap.is_buffering && elapsed >= MEDIA_PLAYING_HEARTBEAT;
                (jumped, periodic)
            }
        };
        let seek_changed =
            self.last_sync_at.is_some() && snap.seek_generation != self.last_seek_generation;
        if key == self.last_key && !position_jumped && !seek_changed && !periodic_due {
            return None;
        }

        self.next_seq = self.next_seq.wrapping_add(1).max(1);
        if allow_start_service {
            self.service_started_once = true;
        }
        self.last_snapshot_version = snapshot_version;
        self.last_seek_generation = snap.seek_generation;
        self.last_sync_at = Some(now);
        self.last_key = key;
        self.last_is_playing = snap.is_playing;
        self.last_is_buffering = snap.is_buffering;
        self.last_position_ms = position_ms;
        self.last_track_id = track.id.clone();
        self.last_artwork_path = effective_artwork_path.clone();

        Some(MediaNotificationState {
            track_id: track.id.clone(),
            title: track.title.clone(),
            artist: track.artist.clone(),
            album: track.album.clone(),
            artwork_path: effective_artwork_path,
            artwork_uri,
            track_uri: track.uri.clone(),
            is_playing: snap.is_playing,
            is_buffering: snap.is_buffering,
            position_ms,
            duration_ms,
            pause_on_noisy: self.pause_on_noisy,
            handle_audio_focus: self.handle_audio_focus,
            seq: self.next_seq,
            allow_start_service,
        })
    }
}

#[derive(Debug, Clone)]
pub struct ActiveTransition {
    pub info: TransitionInfo,
    pub started_at: Instant,
    pub until: Instant,
}

/// Visual handoff triggered only when an active AutoMix transition automatically switches tracks.
#[derive(Debug, Clone)]
pub struct AutoMixVisualTransition {
    pub from_track: AudioTrack,
    pub from_format_badge: String,
    pub from_progress: f32,
    pub to_track_id: String,
    pub started_at: Instant,
}

impl AutoMixVisualTransition {
    pub fn elapsed_secs(&self, now: Instant) -> f32 {
        now.saturating_duration_since(self.started_at).as_secs_f32()
    }
}

impl ActiveTransition {
    pub fn progress(&self, now: Instant) -> f32 {
        let total = self
            .until
            .saturating_duration_since(self.started_at)
            .as_secs_f32();
        if total <= 1e-4 {
            return 1.0;
        }
        (now.saturating_duration_since(self.started_at).as_secs_f32() / total).clamp(0.0, 1.0)
    }
}

pub struct BusicState {
    pub platform: SharedPlatform,
    pub persistence: BusicPersistence,
    pub engine: BusicAudioEngine,
    pub artwork: ArtworkCache,
    pub lyrics_repo: Arc<LyricsRepository>,

    pub tx: WorkerSender,
    pub rx: Receiver<WorkerEvent>,

    // Runtime & UI layout
    pub insets: SafeInsets,
    pub dark_mode: bool,
    pub system_dynamic_palette: Option<SystemDynamicPalette>,
    pub lang: Lang,
    pub language_option: AppLanguageOption,
    pub has_completed_onboarding: bool,
    pub splash_until: Instant,
    pub onboarding_step: usize,
    pub home_entrance_epoch: u64,
    pub app_was_stopped: bool,

    // Navigation & overlays
    pub bottom_tab: BusicBottomTab,
    pub route_stack: Vec<Route>,
    pub route_origins: Vec<Option<SharedElementOrigin>>,
    pub route_visit_ids: Vec<u64>,
    next_route_visit_id: u64,
    pub route_transition: Option<RouteTransition>,
    pub card_reveal: Option<CardRevealFade>,
    pub settings_gear_angle: f32,
    pub show_now_playing: bool,
    /// Retains a media-control / Quick Settings launch request across cold start until the
    /// audio engine restores `playback.current_track` (or the timeout elapses).
    pub pending_open_now_playing_until: Option<Instant>,
    pub show_now_playing_menu: bool,
    pub now_playing_page: NowPlayingPage,
    pub show_queue_sheet: bool,
    pub show_sleep_timer_sheet: bool,
    pub show_stem_mixer_sheet: bool,
    pub show_lyrics_settings_sheet: bool,
    pub show_lyrics_search_sheet: bool,
    pub track_action_target: Option<AudioTrack>,
    pub add_to_playlist_target: Option<AudioTrack>,
    pub show_create_playlist_dialog: bool,
    pub create_playlist_needs_autofocus: bool,
    pub new_playlist_name: String,
    pub show_add_online_source_dialog: bool,
    pub new_source_name: String,
    pub new_source_url: String,
    pub new_source_kind: OnlineSourceKind,
    pub show_netease_login_dialog: bool,
    pub netease_login_ui: NeteaseLoginUiState,
    pub show_qq_account_dialog: bool,
    pub qq_login_ui: QqLoginUiState,
    pub qq_playlist_picker_track: Option<AudioTrack>,
    pub new_qq_playlist_name: String,

    // Library & persisted state
    pub local_tracks: Vec<AudioTrack>,
    pub local_scanning: bool,
    pub online_source_tracks: HashMap<String, Vec<AudioTrack>>,
    pub online_sources: Vec<OnlineSourceConfig>,
    pub favorite_ids: HashSet<String>,
    pub recent_track_ids: Vec<String>,
    pub user_playlists: Vec<UserPlaylist>,
    /// Persistent metadata catalog for cloud/search/user-referenced tracks (survives restarts
    /// and transient search/queue replacements so mixed local + cloud playlists never go empty).
    pub cached_tracks: HashMap<String, AudioTrack>,
    /// Track IDs currently being hydrated from cloud APIs (e.g. legacy playlists with IDs only).
    pub hydrating_track_ids: HashSet<String>,
    pub settings: PlaybackSettings,
    pub library_sub_tab: LibrarySubTab,
    pub track_sort: TrackSortOrder,
    pub lyric_offsets_ms: HashMap<String, i64>,
    pub manual_lyric_bindings: HashMap<String, LyricBinding>,

    // NetEase state
    pub netease_account: Option<NeteaseAccount>,
    pub netease_playlists: Vec<NeteasePlaylistMeta>,
    pub netease_recommend_playlists: Vec<NeteasePlaylistMeta>,
    pub netease_home_albums: Vec<NeteaseAlbumMeta>,
    pub netease_daily_tracks: Vec<AudioTrack>,
    pub netease_liked_ids: HashSet<i64>,
    pub netease_playlist_cache: HashMap<i64, Vec<AudioTrack>>,
    pub netease_playlist_loading: HashSet<i64>,
    pub netease_playlist_errors: HashMap<i64, String>,
    pub netease_album_cache: HashMap<i64, Vec<AudioTrack>>,
    pub netease_album_loading: HashSet<i64>,
    pub netease_album_errors: HashMap<i64, String>,
    pub netease_loading: bool,

    // QQ Music state
    pub qq_session: Option<QqMusicSession>,
    pub qq_playlists: Vec<QqMusicPlaylist>,
    pub qq_liked_ids: HashSet<i64>,
    pub qq_selected_dir_id: Option<i32>,
    pub qq_playlist_cache: HashMap<i32, Vec<AudioTrack>>,
    pub qq_playlist_loading: HashSet<i32>,
    pub qq_playlist_errors: HashMap<i32, String>,
    pub qq_loading: bool,

    // Search state
    pub search_tab: SearchTab,
    pub search_query: String,
    pub recent_searches: Vec<String>,
    pub search_needs_autofocus: bool,
    pub online_search_results: Vec<AudioTrack>,
    pub online_search_loading: bool,

    // Playback & lyrics live state
    pub playback: PlaybackSnapshot,
    last_playback_snapshot_ver: u64,
    pub seek_drag_ms: Option<i64>,
    pub stem_config: StemSeparationConfig,
    pub stem_status: StemEngineStatus,
    pub sleep_timer: SleepTimerState,
    pub sleep_timer_end: Option<Instant>,
    pub active_transition: Option<ActiveTransition>,
    pub automix_visual_transition: Option<AutoMixVisualTransition>,

    pub current_lyrics_track_id: Option<String>,
    pub current_lyrics: Option<ParsedLyrics>,
    pub lyrics_loading: bool,
    pub lyrics_search_query: String,
    pub lyrics_search_results: Vec<AudioTrack>,
    pub lyrics_search_loading: bool,
    pub lyrics_auto_scroll: bool,
    pub lyrics_last_manual_scroll: Option<Instant>,
    pub lyrics_selection_mode: bool,
    pub lyrics_selected_indices: BTreeSet<usize>,

    // Toast & persistence housekeeping
    pub toast: Option<(String, Instant)>,
    pub state_dirty: bool,
    pub last_state_save: Instant,
    pub last_playback_save: Instant,
    media_sync: Arc<std::sync::Mutex<MediaSyncTracker>>,
    pub last_ime_focused: bool,
    pub ime_visible: bool,
}

impl BusicState {
    pub fn new(platform: SharedPlatform) -> Self {
        let persistence = BusicPersistence::new(platform.files_dir());
        let persisted = persistence.load();
        let persisted_playback = persistence.load_last_playback();
        let qq_session = persistence.load_qq_session();

        let ncm = NeteaseClient::global();
        if !persisted.netease_cookies.is_empty() {
            ncm.restore_cookies(&persisted.netease_cookies);
        }
        ncm.update_preferred_quality(persisted.settings.netease_quality);

        let lang_opt = persisted.language;
        let locale_tag = platform.system_locale_tag();
        let lang = lang_opt.resolve(&locale_tag);
        let dark_mode = match persisted.settings.theme_mode {
            ThemeMode::System => platform.is_system_dark_mode(),
            ThemeMode::Light => false,
            ThemeMode::Dark => true,
        };
        let system_dynamic_palette = platform.system_dynamic_palette();

        let opener_platform = platform.clone();
        let content_opener: ContentOpener =
            Arc::new(move |uri: &str| opener_platform.open_content_file(uri));

        let breeze_platform = platform.clone();
        let breeze_loader: ModelBytesLoader =
            Arc::new(move || breeze_platform.load_breeze_model_bytes());

        let beat_platform = platform.clone();
        let beat_loader: ModelBytesLoader =
            Arc::new(move || beat_platform.load_asset_bytes("automix/beat-this-small0-int8.onnx"));

        let key_platform = platform.clone();
        let key_loader: ModelBytesLoader =
            Arc::new(move || key_platform.load_asset_bytes("automix/skey.onnx"));

        let automix_loaders = AutoMixModelLoaders {
            beat_this: Some(beat_loader),
            skey: Some(key_loader),
            breeze: Some(breeze_loader.clone()),
        };

        let engine = BusicAudioEngine::start(
            Some(content_opener),
            Some(breeze_loader),
            automix_loaders,
            persisted.settings.netease_quality,
        );
        let media_sync = Arc::new(std::sync::Mutex::new(MediaSyncTracker::new(
            persisted.settings.pause_on_noisy,
            persisted.settings.handle_audio_focus,
        )));
        let sync_tracker_for_engine = Arc::clone(&media_sync);
        let sync_platform_for_engine = platform.clone();
        engine.set_event_waker(Arc::new(crate::platform::request_ui_repaint));
        engine.set_snapshot_listener(Arc::new(move |snap, version| {
            let payload = sync_tracker_for_engine.lock().ok().and_then(|mut t| {
                t.plan_sync(
                    snap,
                    version,
                    String::new(),
                    None,
                    snap.is_playing,
                    Instant::now(),
                )
            });
            if let Some(payload) = payload {
                sync_platform_for_engine.sync_media_notification(&payload);
            }
        }));
        engine.set_play_mode(persisted.play_mode);
        engine.set_seamless_transition(persisted.settings.seamless_transition);
        engine.set_qq_session(qq_session.clone());

        let mut cached_tracks: HashMap<String, AudioTrack> = HashMap::new();
        for t in persisted
            .netease_cached_tracks
            .into_iter()
            .chain(persisted.qq_music_cached_tracks.into_iter())
            .chain(persisted.netease_library_tracks.into_iter())
            .chain(persisted.netease_public_picks.into_iter())
        {
            cached_tracks.insert(t.id.clone(), t);
        }
        for pl in &persisted.playlists {
            for t in &pl.tracks {
                cached_tracks.insert(t.id.clone(), t.clone());
            }
        }
        if let Some(pb) = persisted_playback {
            for t in &pb.queue {
                if t.source != TrackSource::Local {
                    cached_tracks
                        .entry(t.id.clone())
                        .or_insert_with(|| t.clone());
                }
            }
            if !pb.queue.is_empty() {
                let idx = (pb.current_index.max(0) as usize).min(pb.queue.len() - 1);
                let dur = pb.queue[idx].duration_ms;
                let pos = clamp_restored_position_ms(pb.position_ms, dur);
                engine.restore_queue(pb.queue, idx, pos);
            }
        }

        let lyrics_repo = Arc::new(LyricsRepository::new(platform.cache_dir()));
        let (raw_tx, rx) = mpsc::channel();
        let tx = WorkerSender::new(raw_tx);
        let artwork = ArtworkCache::new(platform.clone());

        let mut online_source_tracks: HashMap<String, Vec<AudioTrack>> = HashMap::new();
        for t in persisted.online_tracks {
            if let Some(sid) = t.source_id.clone() {
                online_source_tracks.entry(sid).or_default().push(t);
            }
        }

        let mut state = Self {
            platform,
            persistence,
            engine,
            artwork,
            lyrics_repo,
            tx,
            rx,
            insets: SafeInsets::default(),
            dark_mode,
            system_dynamic_palette,
            lang,
            language_option: lang_opt,
            has_completed_onboarding: persisted.has_completed_onboarding,
            splash_until: Instant::now() + Duration::from_millis(650),
            onboarding_step: 0,
            home_entrance_epoch: 1,
            app_was_stopped: false,
            bottom_tab: BusicBottomTab::Home,
            route_stack: vec![Route::Root],
            route_origins: vec![None],
            route_visit_ids: vec![0],
            next_route_visit_id: 1,
            route_transition: None,
            card_reveal: None,
            settings_gear_angle: 0.0,
            show_now_playing: false,
            pending_open_now_playing_until: None,
            show_now_playing_menu: false,
            now_playing_page: NowPlayingPage::Cover,
            show_queue_sheet: false,
            show_sleep_timer_sheet: false,
            show_stem_mixer_sheet: false,
            show_lyrics_settings_sheet: false,
            show_lyrics_search_sheet: false,
            track_action_target: None,
            add_to_playlist_target: None,
            show_create_playlist_dialog: false,
            create_playlist_needs_autofocus: false,
            new_playlist_name: String::new(),
            show_add_online_source_dialog: false,
            new_source_name: String::new(),
            new_source_url: String::new(),
            new_source_kind: OnlineSourceKind::PlaylistM3u,
            show_netease_login_dialog: false,
            netease_login_ui: NeteaseLoginUiState::default(),
            show_qq_account_dialog: false,
            qq_login_ui: QqLoginUiState::default(),
            qq_playlist_picker_track: None,
            new_qq_playlist_name: String::new(),
            local_tracks: Vec::new(),
            local_scanning: false,
            online_source_tracks,
            online_sources: persisted.online_sources,
            favorite_ids: persisted.favorite_track_ids,
            recent_track_ids: persisted.recent_track_ids,
            user_playlists: persisted.playlists,
            cached_tracks,
            hydrating_track_ids: HashSet::new(),
            settings: persisted.settings,
            library_sub_tab: LibrarySubTab::Songs,
            track_sort: TrackSortOrder::Default,
            lyric_offsets_ms: persisted.lyric_offsets_ms,
            manual_lyric_bindings: persisted.manual_lyric_bindings,
            netease_account: persisted.netease_account,
            netease_playlists: persisted.netease_playlists,
            netease_recommend_playlists: persisted.netease_recommend_playlists,
            netease_home_albums: persisted.netease_home_albums,
            netease_daily_tracks: persisted.netease_daily_songs,
            netease_liked_ids: persisted.netease_liked_song_ids,
            netease_playlist_cache: persisted.netease_playlist_tracks,
            netease_playlist_loading: HashSet::new(),
            netease_playlist_errors: HashMap::new(),
            netease_album_cache: HashMap::new(),
            netease_album_loading: HashSet::new(),
            netease_album_errors: HashMap::new(),
            netease_loading: false,
            qq_session,
            qq_playlists: Vec::new(),
            qq_liked_ids: HashSet::new(),
            qq_selected_dir_id: None,
            qq_playlist_cache: HashMap::new(),
            qq_playlist_loading: HashSet::new(),
            qq_playlist_errors: HashMap::new(),
            qq_loading: false,
            search_tab: SearchTab::Online,
            search_query: String::new(),
            recent_searches: Vec::new(),
            search_needs_autofocus: false,
            online_search_results: Vec::new(),
            online_search_loading: false,
            playback: PlaybackSnapshot::default(),
            last_playback_snapshot_ver: u64::MAX,
            seek_drag_ms: None,
            stem_config: StemSeparationConfig::default(),
            stem_status: StemEngineStatus::Idle,
            sleep_timer: SleepTimerState::default(),
            sleep_timer_end: None,
            active_transition: None,
            automix_visual_transition: None,
            current_lyrics_track_id: None,
            current_lyrics: None,
            lyrics_loading: false,
            lyrics_search_query: String::new(),
            lyrics_search_results: Vec::new(),
            lyrics_search_loading: false,
            lyrics_auto_scroll: true,
            lyrics_last_manual_scroll: None,
            lyrics_selection_mode: false,
            lyrics_selected_indices: BTreeSet::new(),
            toast: None,
            state_dirty: false,
            last_state_save: Instant::now(),
            last_playback_save: Instant::now(),
            media_sync,
            last_ime_focused: false,
            ime_visible: false,
        };

        state.trigger_local_scan();
        state.refresh_all_online_sources();
        state.refresh_netease_home();
        state.refresh_netease_account();
        if state.qq_session.is_some() {
            state.refresh_qq_playlists();
        }
        state.hydrate_missing_cloud_tracks();
        state
    }

    pub fn is_zh(&self) -> bool {
        self.lang == Lang::Zh
    }

    pub fn t<'a>(&self, zh: &'a str, en: &'a str) -> &'a str {
        if self.is_zh() { zh } else { en }
    }

    pub fn current_lyric_offset_ms(&self) -> i64 {
        self.playback
            .current_track
            .as_ref()
            .and_then(|t| self.lyric_offsets_ms.get(&t.id))
            .copied()
            .unwrap_or(0)
    }

    pub fn set_current_lyric_offset_ms(&mut self, offset_ms: i64) {
        if let Some(id) = self.playback.current_track.as_ref().map(|t| t.id.clone()) {
            let clamped = offset_ms.clamp(-10_000, 10_000);
            if clamped == 0 {
                self.lyric_offsets_ms.remove(&id);
            } else {
                self.lyric_offsets_ms.insert(id, clamped);
            }
            self.mark_dirty();
        }
    }

    pub fn lyrics_show_translation(&self) -> bool {
        matches!(
            self.settings.lyrics_settings.secondary_mode,
            LyricSecondaryMode::Translation | LyricSecondaryMode::Both
        )
    }

    pub fn lyrics_show_romaji(&self) -> bool {
        matches!(
            self.settings.lyrics_settings.secondary_mode,
            LyricSecondaryMode::Romaji | LyricSecondaryMode::Both
        )
    }

    pub fn toggle_lyrics_translation(&mut self) {
        let m = self.settings.lyrics_settings.secondary_mode;
        self.settings.lyrics_settings.secondary_mode = match m {
            LyricSecondaryMode::None => LyricSecondaryMode::Translation,
            LyricSecondaryMode::Translation => LyricSecondaryMode::None,
            LyricSecondaryMode::Romaji => LyricSecondaryMode::Both,
            LyricSecondaryMode::Both => LyricSecondaryMode::Romaji,
        };
        self.mark_dirty();
    }

    pub fn toggle_lyrics_romaji(&mut self) {
        let m = self.settings.lyrics_settings.secondary_mode;
        self.settings.lyrics_settings.secondary_mode = match m {
            LyricSecondaryMode::None => LyricSecondaryMode::Romaji,
            LyricSecondaryMode::Romaji => LyricSecondaryMode::None,
            LyricSecondaryMode::Translation => LyricSecondaryMode::Both,
            LyricSecondaryMode::Both => LyricSecondaryMode::Translation,
        };
        self.mark_dirty();
    }

    pub fn clear_lyrics_selection(&mut self) {
        self.lyrics_selection_mode = false;
        self.lyrics_selected_indices.clear();
        self.lyrics_auto_scroll = true;
        self.lyrics_last_manual_scroll = None;
    }

    pub fn current_route(&self) -> &Route {
        self.route_stack.last().unwrap_or(&Route::Root)
    }

    pub fn current_route_visit_id(&self) -> u64 {
        self.route_visit_ids.last().copied().unwrap_or(0)
    }

    pub fn set_theme_mode(&mut self, mode: ThemeMode) {
        self.settings.theme_mode = mode;
        self.dark_mode = match mode {
            ThemeMode::System => self.platform.is_system_dark_mode(),
            ThemeMode::Light => false,
            ThemeMode::Dark => true,
        };
        self.mark_dirty();
    }

    pub fn set_color_source(&mut self, source: ThemeColorSource) {
        self.settings.color_source = source;
        self.settings.dynamic_artwork_color = source == ThemeColorSource::Artwork;
        if source == ThemeColorSource::Wallpaper {
            self.system_dynamic_palette = self.platform.system_dynamic_palette();
        }
        self.mark_dirty();
    }

    pub fn set_color_seed(&mut self, seed: Md3ColorSeed) {
        self.settings.color_seed = seed;
        self.settings.color_source = ThemeColorSource::Preset;
        self.settings.dynamic_artwork_color = false;
        self.mark_dirty();
    }

    /// Returns the multi-color fluid background palette extracted directly from the currently
    /// playing track's album cover — brightened for Light Mode and deepened for Dark Mode
    /// (with smooth fallback to its deterministic track palette while artwork loads).
    pub fn current_track_fluid_palette(
        &mut self,
        ctx: &Context,
        dark: bool,
    ) -> FluidBackgroundPalette {
        if let Some(track) = self.playback.current_track.clone() {
            if let Some(art) = self.artwork.get_or_load(
                track.album_art_uri.as_deref(),
                Some(track.uri.as_str()),
                track.file_path.as_deref(),
                ctx,
            ) {
                return FluidBackgroundPalette::from_cover_samples(art.fluid_colors, dark);
            }
            return FluidBackgroundPalette::from_track_palette(track.palette(), dark);
        }
        FluidBackgroundPalette::from_cover_samples(
            [
                [24, 34, 62],
                [68, 118, 224],
                [128, 86, 206],
                [42, 148, 166],
                [188, 102, 146],
            ],
            dark,
        )
    }

    fn current_track_artwork_rgb(&mut self, ctx: &Context) -> Option<[u8; 3]> {
        let track = self.playback.current_track.clone()?;
        if let Some(art) = self.artwork.get_or_load(
            track.album_art_uri.as_deref(),
            Some(track.uri.as_str()),
            track.file_path.as_deref(),
            ctx,
        ) {
            return Some(art.accent_rgb);
        }
        let p = track.palette();
        Some([p.accent.r, p.accent.g, p.accent.b])
    }

    /// Resolves the active pure Material Design 3 theme:
    /// - `Wallpaper` (default): genuine Android 14+ system Monet wallpaper dynamic colors.
    /// - `Artwork`: pure MD3 Tonal Spot palette extracted from current track cover art.
    /// - `Preset`: pure MD3 Tonal Spot palette from the selected baseline seed.
    pub fn resolve_md3_theme(&mut self, ctx: &Context) -> BusicTheme {
        let track_rgb = self.current_track_artwork_rgb(ctx);
        match self.settings.color_source {
            ThemeColorSource::Wallpaper => {
                if let Some(sys) = self.system_dynamic_palette {
                    let scheme = if self.dark_mode { sys.dark } else { sys.light };
                    BusicTheme::from_system_scheme(scheme, self.dark_mode, track_rgb)
                } else {
                    BusicTheme::from_seed_rgb(self.settings.color_seed.seed_rgb(), self.dark_mode)
                }
            }
            ThemeColorSource::Artwork => {
                if let Some(rgb) = track_rgb {
                    BusicTheme::from_seed_rgb(rgb, self.dark_mode)
                } else if let Some(sys) = self.system_dynamic_palette {
                    let scheme = if self.dark_mode { sys.dark } else { sys.light };
                    BusicTheme::from_system_scheme(scheme, self.dark_mode, None)
                } else {
                    BusicTheme::from_seed_rgb(self.settings.color_seed.seed_rgb(), self.dark_mode)
                }
            }
            ThemeColorSource::Preset => {
                BusicTheme::from_seed_rgb(self.settings.color_seed.seed_rgb(), self.dark_mode)
            }
        }
    }

    pub fn initial_md3_theme(&self) -> BusicTheme {
        match self.settings.color_source {
            ThemeColorSource::Wallpaper => {
                if let Some(sys) = self.system_dynamic_palette {
                    let scheme = if self.dark_mode { sys.dark } else { sys.light };
                    BusicTheme::from_system_scheme(scheme, self.dark_mode, None)
                } else {
                    BusicTheme::from_seed_rgb(self.settings.color_seed.seed_rgb(), self.dark_mode)
                }
            }
            _ => BusicTheme::from_seed_rgb(self.settings.color_seed.seed_rgb(), self.dark_mode),
        }
    }

    pub fn navigate(&mut self, route: Route) {
        self.navigate_internal(route, None);
    }

    pub fn navigate_from(&mut self, route: Route, origin: SharedElementOrigin) {
        self.navigate_internal(route, Some(origin));
    }

    fn navigate_internal(&mut self, route: Route, origin: Option<SharedElementOrigin>) {
        if self.current_route() == &route {
            return;
        }
        let bg_route = self.current_route().clone();
        let bg_visit_id = self.current_route_visit_id();
        let fg_visit_id = self.next_route_visit_id;
        self.next_route_visit_id = self.next_route_visit_id.wrapping_add(1).max(1);
        if route == Route::Settings {
            self.settings_gear_angle += std::f32::consts::FRAC_PI_2;
        }
        if route == Route::Search {
            self.search_needs_autofocus = true;
        }
        self.card_reveal = None;
        let duration_s = if origin.is_some() { 0.40 } else { 0.30 };
        self.route_stack.push(route.clone());
        self.route_origins.push(origin.clone());
        self.route_visit_ids.push(fg_visit_id);
        self.route_transition = Some(RouteTransition {
            bg_route,
            bg_visit_id,
            fg_route: route,
            fg_visit_id,
            is_forward: true,
            origin,
            start_time: None,
            start_progress: 0.0,
            last_progress: 0.0,
            duration_s,
            dest_art_rect: None,
        });
    }

    pub fn switch_bottom_tab(&mut self, tab: BusicBottomTab) {
        let same_tab = self.bottom_tab == tab;
        self.bottom_tab = tab;
        if self.route_stack.len() > 1 {
            let fg_route = self.current_route().clone();
            let fg_visit_id = self.current_route_visit_id();
            if fg_route == Route::Settings {
                self.settings_gear_angle -= std::f32::consts::PI;
            }
            let top_origin = if same_tab && self.route_stack.len() == 2 {
                self.route_origins.last().cloned().flatten()
            } else {
                None
            };
            let duration_s = if top_origin.is_some() { 0.32 } else { 0.26 };
            self.route_stack.truncate(1);
            self.route_origins.truncate(1);
            self.route_visit_ids.truncate(1);
            self.route_transition = Some(RouteTransition {
                bg_route: Route::Root,
                bg_visit_id: 0,
                fg_route,
                fg_visit_id,
                is_forward: false,
                origin: top_origin,
                start_time: None,
                start_progress: 0.0,
                last_progress: 0.0,
                duration_s,
                dest_art_rect: None,
            });
        }
    }

    pub fn is_route_transitioning(&self) -> bool {
        self.route_transition.is_some()
    }

    /// Returns the `card_key` of the source card currently lifted off the background screen
    /// during a Container Transform so the source card does not double-render beneath it.
    pub fn hidden_source_card_key(&self) -> Option<&str> {
        self.route_transition
            .as_ref()
            .and_then(|tr| tr.origin.as_ref())
            .map(|o| o.card_key.as_str())
    }

    /// Returns the smooth `[0.0..=1.0]` fade-in alpha for a card's **non-shared** interior
    /// elements (counts, waves, buttons, pills, scrims) right after returning from that card.
    /// Shared elements (container fill + cover / badge + title) remain at full `1.0` opacity.
    pub fn non_shared_card_alpha(&self, card_key: &str, ctx: &Context) -> f32 {
        let Some(rev) = self.card_reveal.as_ref() else {
            return 1.0;
        };
        if rev.card_key != card_key {
            return 1.0;
        }
        let now_s = ctx.input(|i| i.time);
        let t = ((now_s - rev.start_time) as f32 / rev.duration_s.max(0.05)).clamp(0.0, 1.0);
        if t < 1.0 {
            ctx.request_repaint();
        }
        t * t * (3.0 - 2.0 * t)
    }

    /// Reports the destination hero artwork geometry of a detail screen during layout.
    /// Returns `true` when the transition compositor is actively flying the shared artwork,
    /// signalling the detail screen to reserve space without double-painting the cover.
    pub fn report_shared_dest_artwork(&mut self, route: &Route, rect: Rect, radius: f32) -> bool {
        if let Some(tr) = self.route_transition.as_mut() {
            if &tr.fg_route == route
                && tr
                    .origin
                    .as_ref()
                    .and_then(|o| o.artwork.as_ref())
                    .is_some()
            {
                tr.dest_art_rect = Some((rect, radius));
                return true;
            }
        }
        false
    }

    pub fn go_back(&mut self) -> bool {
        if self.show_lyrics_search_sheet {
            self.show_lyrics_search_sheet = false;
            return true;
        }
        if self.show_lyrics_settings_sheet {
            self.show_lyrics_settings_sheet = false;
            return true;
        }
        if self.show_stem_mixer_sheet {
            self.show_stem_mixer_sheet = false;
            return true;
        }
        if self.show_sleep_timer_sheet {
            self.show_sleep_timer_sheet = false;
            return true;
        }
        if self.show_queue_sheet {
            self.show_queue_sheet = false;
            return true;
        }
        if self.track_action_target.is_some() {
            self.track_action_target = None;
            return true;
        }
        if self.add_to_playlist_target.is_some() {
            self.add_to_playlist_target = None;
            return true;
        }
        if self.qq_playlist_picker_track.is_some() {
            self.qq_playlist_picker_track = None;
            return true;
        }
        if self.show_create_playlist_dialog {
            self.close_create_playlist_dialog();
            return true;
        }
        if self.show_add_online_source_dialog {
            self.show_add_online_source_dialog = false;
            return true;
        }
        if self.show_netease_login_dialog {
            self.close_netease_login_dialog();
            return true;
        }
        if self.show_qq_account_dialog {
            self.close_qq_account_dialog();
            return true;
        }
        if self.lyrics_selection_mode {
            self.clear_lyrics_selection();
            return true;
        }
        if self.show_now_playing_menu {
            self.show_now_playing_menu = false;
            return true;
        }
        if self.show_now_playing {
            self.show_now_playing = false;
            self.pending_open_now_playing_until = None;
            self.show_now_playing_menu = false;
            self.clear_lyrics_selection();
            return true;
        }
        if self.route_stack.len() > 1 {
            let fg_route = self.route_stack.pop().unwrap_or(Route::Root);
            if fg_route == Route::Settings {
                self.settings_gear_angle -= std::f32::consts::PI;
            }
            if fg_route == Route::Search {
                self.search_needs_autofocus = false;
                if self.last_ime_focused || self.ime_visible {
                    self.last_ime_focused = false;
                    self.platform.set_soft_keyboard(false);
                }
            }
            let origin = self.route_origins.pop().flatten();
            let fg_visit_id = self.route_visit_ids.pop().unwrap_or(0);
            let bg_route = self.current_route().clone();
            let bg_visit_id = self.current_route_visit_id();
            // If reversing an in-flight forward transition of the same pair, preserve continuity
            let (start_progress, prev_dest) = match self.route_transition.as_ref() {
                Some(prev) if prev.is_forward && prev.fg_route == fg_route => (
                    (1.0 - prev.last_progress).clamp(0.0, 0.92),
                    prev.dest_art_rect,
                ),
                _ => (0.0, None),
            };
            let duration_s = if origin.is_some() { 0.36 } else { 0.30 };
            self.route_transition = Some(RouteTransition {
                bg_route,
                bg_visit_id,
                fg_route,
                fg_visit_id,
                is_forward: false,
                origin,
                start_time: None,
                start_progress,
                last_progress: start_progress,
                duration_s,
                dest_art_rect: prev_dest,
            });
            return true;
        }
        false
    }

    pub fn show_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now() + Duration::from_secs(3)));
    }

    pub fn all_library_tracks(&self) -> Vec<AudioTrack> {
        let mut all = self.local_tracks.clone();
        for src in &self.online_sources {
            if let Some(tracks) = self.online_source_tracks.get(&src.id) {
                all.extend(tracks.iter().cloned());
            }
        }
        all
    }

    pub fn remember_track(&mut self, track: &AudioTrack) {
        self.cached_tracks.insert(track.id.clone(), track.clone());
    }

    pub fn find_track_by_id(&self, id: &str) -> Option<AudioTrack> {
        if let Some(t) = self.local_tracks.iter().find(|t| t.id == id) {
            return Some(t.clone());
        }
        for tracks in self.online_source_tracks.values() {
            if let Some(t) = tracks.iter().find(|t| t.id == id) {
                return Some(t.clone());
            }
        }
        if let Some(t) = self.netease_daily_tracks.iter().find(|t| t.id == id) {
            return Some(t.clone());
        }
        for tracks in self.netease_playlist_cache.values() {
            if let Some(t) = tracks.iter().find(|t| t.id == id) {
                return Some(t.clone());
            }
        }
        for tracks in self.netease_album_cache.values() {
            if let Some(t) = tracks.iter().find(|t| t.id == id) {
                return Some(t.clone());
            }
        }
        for tracks in self.qq_playlist_cache.values() {
            if let Some(t) = tracks.iter().find(|t| t.id == id) {
                return Some(t.clone());
            }
        }
        if let Some(t) = self.online_search_results.iter().find(|t| t.id == id) {
            return Some(t.clone());
        }
        if let Some(t) = self.playback.current_track.as_ref()
            && t.id == id
        {
            return Some(t.clone());
        }
        if let Some(t) = self.playback.queue.iter().find(|t| t.id == id) {
            return Some(t.clone());
        }
        if let Some(t) = self.cached_tracks.get(id) {
            return Some(t.clone());
        }
        for pl in &self.user_playlists {
            if let Some(t) = pl.tracks.iter().find(|t| t.id == id) {
                return Some(t.clone());
            }
        }
        None
    }

    pub fn resolve_playlist_tracks(&self, pl: &UserPlaylist) -> Vec<AudioTrack> {
        let mut out = Vec::with_capacity(pl.track_ids.len());
        let mut seen = HashSet::with_capacity(pl.track_ids.len());
        for id in &pl.track_ids {
            if !seen.insert(id.as_str()) {
                continue;
            }
            if let Some(t) = self
                .find_track_by_id(id)
                .or_else(|| pl.tracks.iter().find(|t| t.id == *id).cloned())
            {
                out.push(t);
            }
        }
        out
    }

    pub fn is_playlist_hydrating(&self, pl: &UserPlaylist) -> bool {
        pl.track_ids
            .iter()
            .any(|id| self.hydrating_track_ids.contains(id))
    }

    pub fn hydrate_missing_cloud_tracks(&mut self) {
        let mut missing: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let mut consider = |id: &str, state_ref: &Self| {
            if !state_ref.hydrating_track_ids.contains(id)
                && state_ref.find_track_by_id(id).is_none()
                && seen.insert(id.to_string())
            {
                missing.push(id.to_string());
            }
        };
        for pl in &self.user_playlists {
            for id in &pl.track_ids {
                consider(id, self);
            }
        }
        for id in &self.favorite_ids {
            consider(id, self);
        }
        for id in &self.recent_track_ids {
            consider(id, self);
        }
        if missing.is_empty() {
            return;
        }

        let mut ncm_ids: Vec<i64> = Vec::new();
        let mut qq_mids: Vec<String> = Vec::new();
        let mut requested_ids: Vec<String> = Vec::new();
        for id in missing {
            if let Some(num) = id.strip_prefix("ncm_").and_then(|s| s.parse::<i64>().ok())
                && num > 0
            {
                ncm_ids.push(num);
                requested_ids.push(id);
            } else if let Some(mid) = id.strip_prefix("qq_").filter(|s| !s.is_empty()) {
                qq_mids.push(mid.to_string());
                requested_ids.push(id);
            }
        }
        if requested_ids.is_empty() {
            return;
        }
        for id in &requested_ids {
            self.hydrating_track_ids.insert(id.clone());
        }

        let tx = self.tx.clone();
        let qq_session = self.qq_session.clone();
        std::thread::spawn(move || {
            let mut hydrated = Vec::new();
            if !ncm_ids.is_empty() {
                let client = NeteaseClient::global();
                client.ensure_anonymous_session();
                if let Ok(list) = client.fetch_songs_by_ids(&ncm_ids, "NetEase", "netease_saved") {
                    hydrated.extend(list);
                }
            }
            for mid in &qq_mids {
                if let Ok(Some(track)) = qqmusic::fetch_song_by_mid(mid, qq_session.as_ref()) {
                    hydrated.push(track);
                }
            }
            let _ = tx.send(WorkerEvent::TracksHydrated {
                requested_ids,
                tracks: hydrated,
            });
        });
    }

    pub fn filtered_local_tracks(&self) -> Vec<AudioTrack> {
        let mut list = self.local_tracks.clone();
        match self.track_sort {
            TrackSortOrder::Default => {}
            TrackSortOrder::Title => {
                list.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
            }
            TrackSortOrder::Artist => {
                list.sort_by(|a, b| a.artist.to_lowercase().cmp(&b.artist.to_lowercase()))
            }
            TrackSortOrder::Duration => list.sort_by(|a, b| b.duration_ms.cmp(&a.duration_ms)),
        }
        list
    }

    pub fn local_albums(&self) -> Vec<AlbumGroup> {
        let mut map: BTreeMap<String, Vec<AudioTrack>> = BTreeMap::new();
        for track in self.filtered_local_tracks() {
            let key = format!("{}||{}", track.album, track.artist);
            map.entry(key).or_default().push(track);
        }
        let mut groups: Vec<AlbumGroup> = map
            .into_iter()
            .map(|(id, tracks)| {
                let first = &tracks[0];
                let is_hi_res = tracks.iter().any(|t| {
                    t.file_path
                        .as_deref()
                        .map(|p| p.to_ascii_lowercase().ends_with(".flac"))
                        .unwrap_or(false)
                });
                AlbumGroup {
                    id,
                    title: first.album.clone(),
                    artist: first.artist.clone(),
                    badge: if is_hi_res {
                        "SQ".into()
                    } else {
                        "LOCAL".into()
                    },
                    source: TrackSource::Local,
                    is_hi_res,
                    album_art_uri: first.album_art_uri.clone(),
                    palette: first.palette(),
                    tracks,
                }
            })
            .collect();
        // Strict deterministic total order (prevents per-frame carousel shuffling when track counts tie!)
        groups.sort_by(|a, b| {
            let a_latest = a.tracks.iter().map(|t| t.date_added_sec).max().unwrap_or(0);
            let b_latest = b.tracks.iter().map(|t| t.date_added_sec).max().unwrap_or(0);
            b.tracks
                .len()
                .cmp(&a.tracks.len())
                .then_with(|| b_latest.cmp(&a_latest))
                .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
                .then_with(|| a.artist.to_lowercase().cmp(&b.artist.to_lowercase()))
                .then_with(|| a.id.cmp(&b.id))
        });
        groups
    }

    pub fn local_folders(&self) -> Vec<FolderGroup> {
        let mut map: BTreeMap<String, (String, Vec<AudioTrack>)> = BTreeMap::new();
        for track in self.filtered_local_tracks() {
            let key = if track.folder_path.is_empty() {
                track.folder_name.clone()
            } else {
                track.folder_path.clone()
            };
            map.entry(key)
                .or_insert_with(|| (track.folder_name.clone(), Vec::new()))
                .1
                .push(track);
        }
        let mut out: Vec<FolderGroup> = map
            .into_iter()
            .map(|(path, (name, tracks))| FolderGroup { name, path, tracks })
            .collect();
        // Strict deterministic total order when multiple folders have equal track counts
        out.sort_by(|a, b| {
            b.tracks
                .len()
                .cmp(&a.tracks.len())
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                .then_with(|| a.path.cmp(&b.path))
        });
        out
    }

    pub fn favorite_tracks(&self) -> Vec<AudioTrack> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for track in self.all_library_tracks() {
            if self.favorite_ids.contains(&track.id) && seen.insert(track.id.clone()) {
                out.push(track);
            }
        }
        let mut extra_ids: Vec<&String> = self
            .favorite_ids
            .iter()
            .filter(|id| !seen.contains(*id))
            .collect();
        extra_ids.sort();
        for id in extra_ids {
            if let Some(t) = self.find_track_by_id(id) {
                if seen.insert(t.id.clone()) {
                    out.push(t);
                }
            }
        }
        out
    }

    pub fn recent_tracks(&self) -> Vec<AudioTrack> {
        let mut out = Vec::new();
        for id in &self.recent_track_ids {
            if let Some(t) = self.find_track_by_id(id) {
                out.push(t);
            }
        }
        out
    }

    pub fn is_track_favorited(&self, track: &AudioTrack) -> bool {
        if self.favorite_ids.contains(&track.id) {
            return true;
        }
        if let Some(ncm_id) = track.netease_song_id {
            if self.netease_liked_ids.contains(&ncm_id) {
                return true;
            }
        }
        if let Some(qq_id) = track.qq_music_song_id() {
            if self.qq_liked_ids.contains(&qq_id) {
                return true;
            }
        }
        false
    }

    // ===== Actions =====

    pub fn play_track(&mut self, track: AudioTrack, queue: Vec<AudioTrack>) {
        self.remember_track(&track);
        self.record_recent(&track.id);
        self.engine.play_track(track.clone(), queue);
        self.ensure_lyrics_for_track(&track, false);
    }

    pub fn play_all_shuffled(&mut self, tracks: Vec<AudioTrack>) {
        if tracks.is_empty() {
            return;
        }
        self.engine
            .set_play_mode(busic_core::model::PlayMode::Shuffle);
        self.mark_dirty();
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.subsec_nanos() as usize)
            .unwrap_or(0);
        let pick = tracks[seed % tracks.len()].clone();
        self.play_track(pick, tracks);
    }

    pub fn toggle_favorite(&mut self, track: &AudioTrack) {
        let now_fav = !self.is_track_favorited(track);
        if now_fav {
            self.remember_track(track);
            self.favorite_ids.insert(track.id.clone());
        } else {
            self.favorite_ids.remove(&track.id);
        }
        self.mark_dirty();

        if let (Some(ncm_id), Some(_)) = (track.netease_song_id, &self.netease_account) {
            if now_fav {
                self.netease_liked_ids.insert(ncm_id);
            } else {
                self.netease_liked_ids.remove(&ncm_id);
            }
            std::thread::spawn(move || {
                let _ = NeteaseClient::global().toggle_like_song(ncm_id, now_fav);
            });
        }

        if let (Some(qq_id), Some(session)) = (track.qq_music_song_id(), self.qq_session.clone()) {
            if now_fav {
                self.qq_liked_ids.insert(qq_id);
            } else {
                self.qq_liked_ids.remove(&qq_id);
            }
            let liked_pl = self
                .qq_playlists
                .iter()
                .find(|p| p.is_liked())
                .cloned()
                .unwrap_or(QqMusicPlaylist {
                    directory_id: QqMusicPlaylist::LIKED_DIRECTORY,
                    id: 0,
                    name: "我喜欢".to_string(),
                    count: 0,
                });
            let trk = track.clone();
            let tx = self.tx.clone();
            std::thread::spawn(move || {
                let _ = qqmusic::edit_playlist(&session, &liked_pl, &trk, now_fav);
                let _ = tx.send(WorkerEvent::QqActionDone(if now_fav {
                    "已同步到 QQ 音乐我喜欢".to_string()
                } else {
                    "已从 QQ 音乐我喜欢移除".to_string()
                }));
            });
        }
    }

    pub fn record_recent(&mut self, track_id: &str) {
        self.recent_track_ids.retain(|id| id != track_id);
        self.recent_track_ids.insert(0, track_id.to_string());
        if self.recent_track_ids.len() > 200 {
            self.recent_track_ids.truncate(200);
        }
        self.mark_dirty();
    }

    pub fn open_create_playlist_dialog(&mut self) {
        self.new_playlist_name.clear();
        self.show_create_playlist_dialog = true;
        self.create_playlist_needs_autofocus = true;
    }

    pub fn close_create_playlist_dialog(&mut self) {
        self.show_create_playlist_dialog = false;
        self.create_playlist_needs_autofocus = false;
        if self.last_ime_focused || self.ime_visible {
            self.last_ime_focused = false;
            self.platform.set_soft_keyboard(false);
        }
    }

    pub fn create_user_playlist(&mut self, name: String) -> Option<String> {
        let trimmed = name.trim().to_string();
        if trimmed.is_empty() {
            return None;
        }
        let id = format!("pl_{}", now_epoch_ms());
        self.user_playlists.push(UserPlaylist {
            id: id.clone(),
            name: trimmed,
            track_ids: Vec::new(),
            tracks: Vec::new(),
            created_at_ms: now_epoch_ms(),
        });
        self.mark_dirty();
        Some(id)
    }

    pub fn add_track_to_playlist(&mut self, playlist_id: &str, track: &AudioTrack) {
        self.add_track_to_playlist_inner(playlist_id, track, true);
    }

    pub fn add_track_to_playlist_silent(&mut self, playlist_id: &str, track: &AudioTrack) {
        self.add_track_to_playlist_inner(playlist_id, track, false);
    }

    fn add_track_to_playlist_inner(
        &mut self,
        playlist_id: &str,
        track: &AudioTrack,
        show_toast: bool,
    ) {
        self.remember_track(track);
        let mut added_name: Option<String> = None;
        let mut updated_snapshot = false;
        if let Some(pl) = self.user_playlists.iter_mut().find(|p| p.id == playlist_id) {
            if !pl.track_ids.iter().any(|id| id == &track.id) {
                pl.track_ids.push(track.id.clone());
                added_name = Some(pl.name.clone());
            }
            if let Some(existing) = pl.tracks.iter_mut().find(|t| t.id == track.id) {
                *existing = track.clone();
            } else {
                pl.tracks.push(track.clone());
                updated_snapshot = true;
            }
        }
        if added_name.is_some() || updated_snapshot {
            self.mark_dirty();
        }
        if show_toast && let Some(name) = added_name {
            let msg = format!("{} {name}", self.t("已添加到", "Added to"));
            self.show_toast(msg);
        }
    }

    pub fn delete_user_playlist(&mut self, playlist_id: &str) {
        self.user_playlists.retain(|p| p.id != playlist_id);
        self.mark_dirty();
    }

    pub fn update_stem_config(&mut self, config: StemSeparationConfig) {
        self.stem_config = config;
        LiveStemController::global().update_config(config);
    }

    pub fn set_language(&mut self, opt: AppLanguageOption) {
        self.language_option = opt;
        self.lang = opt.resolve(&self.platform.system_locale_tag());
        self.mark_dirty();
    }

    pub fn set_netease_quality(&mut self, quality: NeteaseQuality) {
        self.settings.netease_quality = quality;
        NeteaseClient::global().update_preferred_quality(quality);
        self.engine.set_preferred_quality(quality);
        self.mark_dirty();
    }

    pub fn set_seamless_transition(&mut self, enabled: bool) {
        self.settings.seamless_transition = enabled;
        if !enabled {
            self.active_transition = None;
        }
        self.engine.set_seamless_transition(enabled);
        self.mark_dirty();
    }

    pub fn set_sleep_timer(&mut self, option: SleepTimerOption) {
        match option {
            SleepTimerOption::Off => {
                self.sleep_timer = SleepTimerState::default();
                self.sleep_timer_end = None;
            }
            SleepTimerOption::AfterTrack => {
                self.sleep_timer = SleepTimerState {
                    active_option: option,
                    remaining_seconds: 0,
                    stop_after_current_track: true,
                };
                self.sleep_timer_end = None;
            }
            other => {
                let mins = other.minutes().unwrap_or(15);
                self.sleep_timer = SleepTimerState {
                    active_option: other,
                    remaining_seconds: mins * 60,
                    stop_after_current_track: false,
                };
                self.sleep_timer_end =
                    Some(Instant::now() + Duration::from_secs((mins as u64) * 60));
            }
        }
    }

    pub fn mark_dirty(&mut self) {
        self.state_dirty = true;
    }

    pub fn flush_persistence(&mut self) {
        // Ensure every playlist carries resolved AudioTrack snapshots before persisting
        let mut persisted_playlists = self.user_playlists.clone();
        for pl in &mut persisted_playlists {
            let resolved = self.resolve_playlist_tracks(pl);
            if !resolved.is_empty() {
                pl.tracks = resolved;
            }
        }
        self.user_playlists = persisted_playlists.clone();

        let mut online_tracks = Vec::new();
        for tracks in self.online_source_tracks.values() {
            online_tracks.extend(tracks.iter().cloned());
        }

        // Persist referenced & cached cloud tracks (prioritizing playlists, favorites, recents)
        let mut netease_cached_tracks = Vec::new();
        let mut qq_music_cached_tracks = Vec::new();
        let mut seen_cloud: HashSet<String> = HashSet::new();
        let mut push_cloud = |t: AudioTrack| {
            if !seen_cloud.insert(t.id.clone()) {
                return;
            }
            match t.source {
                TrackSource::Netease => netease_cached_tracks.push(t),
                TrackSource::QqMusic => qq_music_cached_tracks.push(t),
                _ => {}
            }
        };
        for pl in &persisted_playlists {
            for t in &pl.tracks {
                push_cloud(t.clone());
            }
        }
        for id in &self.favorite_ids {
            if let Some(t) = self.find_track_by_id(id) {
                push_cloud(t);
            }
        }
        for id in &self.recent_track_ids {
            if let Some(t) = self.find_track_by_id(id) {
                push_cloud(t);
            }
        }
        for t in self.cached_tracks.values() {
            push_cloud(t.clone());
        }

        let data = PersistedBusicData {
            favorite_track_ids: self.favorite_ids.clone(),
            recent_track_ids: self.recent_track_ids.clone(),
            playlists: persisted_playlists,
            online_sources: self.online_sources.clone(),
            online_tracks,
            play_mode: self.playback.play_mode,
            settings: self.settings.clone(),
            language: self.language_option,
            last_track_id: self.playback.current_track.as_ref().map(|t| t.id.clone()),
            netease_cookies: NeteaseClient::global().export_cookies(),
            netease_account: self.netease_account.clone(),
            netease_playlists: self.netease_playlists.clone(),
            netease_daily_songs: self.netease_daily_tracks.clone(),
            netease_liked_song_ids: self.netease_liked_ids.clone(),
            netease_recommend_playlists: self.netease_recommend_playlists.clone(),
            netease_home_albums: self.netease_home_albums.clone(),
            netease_public_picks: Vec::new(),
            netease_playlist_tracks: self.netease_playlist_cache.clone(),
            netease_cached_tracks,
            qq_music_cached_tracks,
            netease_library_tracks: Vec::new(),
            lyric_offsets_ms: self.lyric_offsets_ms.clone(),
            manual_lyric_bindings: self.manual_lyric_bindings.clone(),
            has_completed_onboarding: self.has_completed_onboarding,
        };
        let _ = self.persistence.save(&data);
        self.state_dirty = false;
        self.last_state_save = Instant::now();

        let pb = PersistedPlaybackState {
            queue: self.playback.queue.clone(),
            current_index: self
                .playback
                .current_index
                .map(|i| i as isize)
                .unwrap_or(-1),
            current_track_id: self.playback.current_track.as_ref().map(|t| t.id.clone()),
            position_ms: self.playback.position_ms,
            play_mode: self.playback.play_mode,
            updated_at_ms: now_epoch_ms(),
        };
        let _ = self.persistence.save_last_playback(&pb);
        self.last_playback_save = Instant::now();
    }

    // ===== Background Tasks =====

    pub fn trigger_local_scan(&mut self) {
        if self.local_scanning {
            return;
        }
        self.local_scanning = true;
        let platform = self.platform.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let tracks = platform.scan_local_audio();
            let _ = tx.send(WorkerEvent::LocalScanFinished(tracks));
        });
    }

    pub fn add_online_source(&mut self, name: String, url: String, kind: OnlineSourceKind) {
        let trimmed_url = url.trim().to_string();
        if trimmed_url.is_empty() {
            return;
        }
        let final_name = if name.trim().is_empty() {
            trimmed_url.clone()
        } else {
            name.trim().to_string()
        };
        let cfg = OnlineSourceConfig {
            id: format!("src_{}", now_epoch_ms()),
            name: final_name,
            url: trimmed_url,
            kind,
            track_count: 0,
            last_synced_epoch_ms: 0,
            last_error: None,
        };
        self.online_sources.push(cfg.clone());
        self.mark_dirty();
        self.refresh_single_online_source(cfg);
    }

    pub fn remove_online_source(&mut self, source_id: &str) {
        self.online_sources.retain(|s| s.id != source_id);
        self.online_source_tracks.remove(source_id);
        self.mark_dirty();
    }

    pub fn refresh_all_online_sources(&self) {
        for cfg in self.online_sources.clone() {
            self.refresh_single_online_source(cfg);
        }
    }

    pub fn refresh_single_online_source(&self, cfg: OnlineSourceConfig) {
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let res = fetch_online_source(&cfg);
            let _ = tx.send(WorkerEvent::OnlineSourceTracks {
                source: res.source,
                tracks: res.tracks,
                error: res.error_message,
            });
        });
    }

    pub fn refresh_netease_home(&mut self) {
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let client = NeteaseClient::global();
            let recommend = client.fetch_recommend_playlists(16).unwrap_or_default();
            let albums = client.fetch_home_albums(12).unwrap_or_default();
            let _ = tx.send(WorkerEvent::NeteaseDiscovery { recommend, albums });
        });
    }

    pub fn refresh_netease_account(&mut self) {
        self.netease_loading = true;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let client = NeteaseClient::global();
            let account = client.fetch_login_status().ok().flatten();
            let (playlists, liked_ids, daily) = if let Some(acc) = &account {
                let pls = client.fetch_user_playlists(acc.user_id).unwrap_or_default();
                let likes = client.fetch_like_list(acc.user_id).unwrap_or_default();
                let daily = client.fetch_daily_recommend_songs().unwrap_or_default();
                (pls, likes, daily)
            } else {
                (Vec::new(), HashSet::new(), Vec::new())
            };
            let _ = tx.send(WorkerEvent::NeteaseAccountLoaded {
                account,
                playlists,
                liked_ids,
                daily,
            });
        });
    }

    pub fn load_netease_playlist_tracks(&mut self, meta: &NeteasePlaylistMeta) {
        let id = meta.id;
        if !self.netease_playlist_loading.insert(id) {
            return;
        }
        self.netease_playlist_errors.remove(&id);
        let name = meta.name.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            match NeteaseClient::global().fetch_playlist_tracks(id, &name) {
                Ok(tracks) => {
                    let _ = tx.send(WorkerEvent::NeteasePlaylistTracks {
                        playlist_id: id,
                        tracks,
                    });
                }
                Err(err) => {
                    let _ = tx.send(WorkerEvent::NeteasePlaylistError {
                        playlist_id: id,
                        error: err,
                    });
                }
            }
        });
    }

    pub fn load_netease_album_tracks(&mut self, meta: &NeteaseAlbumMeta) {
        let id = meta.id;
        if !self.netease_album_loading.insert(id) {
            return;
        }
        self.netease_album_errors.remove(&id);
        let name = meta.name.clone();
        let tx = self.tx.clone();
        std::thread::spawn(
            move || match NeteaseClient::global().fetch_album_tracks(id, &name) {
                Ok(tracks) => {
                    let _ = tx.send(WorkerEvent::NeteaseAlbumTracks {
                        album_id: id,
                        tracks,
                    });
                }
                Err(err) => {
                    let _ = tx.send(WorkerEvent::NeteaseAlbumError {
                        album_id: id,
                        error: err,
                    });
                }
            },
        );
    }

    pub fn start_netease_qr_login(&mut self) {
        self.netease_login_ui.qr_loading = true;
        self.netease_login_ui.error = None;
        self.netease_login_ui.qr_status = self.t("正在生成二维码…", "Generating QR…").to_string();
        let tx = self.tx.clone();
        std::thread::spawn(move || match NeteaseClient::global().create_qr_key() {
            Ok(qr) => match generate_qr_image(&qr.qr_url) {
                Ok(img) => {
                    let _ = tx.send(WorkerEvent::NeteaseQrReady {
                        key: qr.key,
                        url: qr.qr_url,
                        width: img.width as usize,
                        height: img.height as usize,
                        rgba: img.rgba,
                        png: img.png_bytes,
                    });
                }
                Err(err) => {
                    let _ = tx.send(WorkerEvent::NeteaseError(err));
                }
            },
            Err(err) => {
                let _ = tx.send(WorkerEvent::NeteaseError(err));
            }
        });
    }

    pub fn submit_netease_cookie(&mut self) {
        let cookie = self.netease_login_ui.cookie_input.trim().to_string();
        if cookie.is_empty() {
            return;
        }
        self.netease_login_ui.cookie_busy = true;
        self.netease_login_ui.error = None;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let res = NeteaseClient::global().login_with_cookie(&cookie);
            let _ = tx.send(WorkerEvent::NeteaseCookieLoginResult(res));
        });
    }

    pub fn logout_netease(&mut self) {
        NeteaseClient::global().clear_session();
        self.netease_account = None;
        self.netease_playlists.clear();
        self.netease_liked_ids.clear();
        self.netease_daily_tracks.clear();
        self.mark_dirty();
        self.show_toast(
            self.t("已退出网易云账号", "Signed out of NetEase")
                .to_string(),
        );
    }

    pub fn close_netease_login_dialog(&mut self) {
        self.show_netease_login_dialog = false;
        if let Some(uri) = self.netease_login_ui.saved_qr_uri.take() {
            self.platform.delete_saved_qr(&uri);
        }
        self.netease_login_ui.qr_key = None;
    }

    pub fn start_qq_qr_login(&mut self, method: QqMusicLoginMethod) {
        self.qq_login_ui.method = method;
        self.qq_login_ui.qr_loading = true;
        self.qq_login_ui.qr_code = None;
        self.qq_login_ui.error = None;
        self.qq_login_ui.qr_status = self
            .t("正在获取登录二维码…", "Loading QR code…")
            .to_string();
        let tx = self.tx.clone();
        std::thread::spawn(move || match qqmusic::create_qr(method) {
            Ok(qr) => match normalize_remote_qr_image(&qr.image_bytes) {
                Ok(img) => {
                    let _ = tx.send(WorkerEvent::QqQrReady {
                        qr,
                        width: img.width as usize,
                        height: img.height as usize,
                        rgba: img.rgba,
                        png: img.png_bytes,
                    });
                }
                Err(e) => {
                    let _ = tx.send(WorkerEvent::QqError(format!("QR decode failed: {e}")));
                }
            },
            Err(err) => {
                let _ = tx.send(WorkerEvent::QqError(err));
            }
        });
    }

    pub fn close_qq_account_dialog(&mut self) {
        self.show_qq_account_dialog = false;
        if let Some(uri) = self.qq_login_ui.saved_qr_uri.take() {
            self.platform.delete_saved_qr(&uri);
        }
        self.qq_login_ui.qr_code = None;
    }

    pub fn logout_qq(&mut self) {
        self.qq_session = None;
        let _ = self.persistence.clear_qq_session();
        self.engine.set_qq_session(None);
        self.qq_playlists.clear();
        self.qq_liked_ids.clear();
        self.qq_playlist_cache.clear();
        self.qq_playlist_loading.clear();
        self.qq_playlist_errors.clear();
        self.show_toast(
            self.t("已退出 QQ 音乐账号", "Signed out of QQ Music")
                .to_string(),
        );
    }

    pub fn refresh_qq_playlists(&mut self) {
        let Some(session) = self.qq_session.clone() else {
            return;
        };
        self.qq_loading = true;
        let tx = self.tx.clone();
        std::thread::spawn(move || match qqmusic::playlists(&session) {
            Ok(playlists) => {
                let mut liked_ids = Vec::new();
                if let Some(liked) = playlists.iter().find(|p| p.is_liked()) {
                    if let Ok(tracks) = qqmusic::playlist_tracks(&session, liked) {
                        liked_ids = tracks.iter().filter_map(|t| t.qq_music_song_id()).collect();
                    }
                }
                let _ = tx.send(WorkerEvent::QqPlaylistsLoaded {
                    playlists,
                    liked_ids,
                });
            }
            Err(err) => {
                let _ = tx.send(WorkerEvent::QqError(err));
            }
        });
    }

    pub fn load_qq_playlist_tracks(&mut self, pl: QqMusicPlaylist) {
        let Some(session) = self.qq_session.clone() else {
            return;
        };
        let dir_id = pl.directory_id;
        self.qq_selected_dir_id = Some(dir_id);
        if !self.qq_playlist_loading.insert(dir_id) {
            return;
        }
        self.qq_playlist_errors.remove(&dir_id);
        let tx = self.tx.clone();
        std::thread::spawn(move || match qqmusic::playlist_tracks(&session, &pl) {
            Ok(tracks) => {
                let _ = tx.send(WorkerEvent::QqPlaylistTracks { dir_id, tracks });
            }
            Err(err) => {
                let _ = tx.send(WorkerEvent::QqPlaylistError { dir_id, error: err });
            }
        });
    }

    pub fn record_search_history(&mut self, raw: &str) {
        let q = raw.trim().to_string();
        if q.is_empty() {
            return;
        }
        self.recent_searches.retain(|s| s != &q);
        self.recent_searches.insert(0, q);
        self.recent_searches.truncate(10);
    }

    pub fn trigger_online_search(&mut self) {
        let q = self.search_query.trim().to_string();
        if q.is_empty() {
            self.online_search_results.clear();
            return;
        }
        self.record_search_history(&q);
        self.online_search_loading = true;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let res = search_online_songs(&q, 30);
            let _ = tx.send(WorkerEvent::OnlineSearchDone {
                query: q,
                tracks: res.tracks,
            });
        });
    }

    pub fn ensure_lyrics_for_track(&mut self, track: &AudioTrack, force_refresh: bool) {
        if !force_refresh
            && self.current_lyrics_track_id.as_deref() == Some(&track.id)
            && (self.current_lyrics.is_some() || self.lyrics_loading)
        {
            return;
        }
        self.current_lyrics_track_id = Some(track.id.clone());
        self.current_lyrics = None;
        self.lyrics_loading = true;
        self.clear_lyrics_selection();

        let repo = self.lyrics_repo.clone();
        let platform = self.platform.clone();
        let binding = self.manual_lyric_bindings.get(&track.id).copied();
        let t = track.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let embedded_override = if t.source == TrackSource::Local
                && binding.is_none()
                && t.uri.starts_with("content://")
            {
                let ext = t
                    .file_path
                    .as_deref()
                    .and_then(|p| std::path::Path::new(p).extension().and_then(|e| e.to_str()));
                platform
                    .open_content_file(&t.uri)
                    .ok()
                    .and_then(|mut f| read_embedded_lyrics(&mut f, ext))
            } else {
                None
            };
            let parsed = repo
                .load_lyrics(
                    &t,
                    binding,
                    force_refresh,
                    embedded_override,
                    &DefaultOnlineLyricsProvider,
                )
                .ok()
                .flatten();
            let _ = tx.send(WorkerEvent::LyricsLoaded {
                track_id: t.id,
                lyrics: parsed,
            });
        });
    }

    pub fn trigger_lyrics_search(&mut self) {
        let q = self.lyrics_search_query.trim().to_string();
        if q.is_empty() {
            return;
        }
        self.lyrics_search_loading = true;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let res = search_online_songs(&q, 20);
            let _ = tx.send(WorkerEvent::LyricsSearchDone(res.tracks));
        });
    }

    pub fn apply_lyric_candidate(&mut self, candidate: &AudioTrack) {
        let Some(track) = self.playback.current_track.clone() else {
            return;
        };
        let Some(binding) = candidate.to_lyric_binding() else {
            return;
        };
        self.manual_lyric_bindings.insert(track.id.clone(), binding);
        self.mark_dirty();
        self.show_lyrics_search_sheet = false;
        self.ensure_lyrics_for_track(&track, true);
        self.show_toast(self.t("已绑定新歌词", "Lyric match applied").to_string());
    }

    // ===== Per-frame Tick =====

    pub fn tick(&mut self, ctx: &Context) {
        for evt in drain_platform_events() {
            match evt {
                PlatformEvent::MediaPlay => self.engine.play(),
                PlatformEvent::MediaPause => self.engine.pause(),
                PlatformEvent::MediaPlayPause => self.engine.toggle_play_pause(),
                PlatformEvent::MediaNext => self.engine.skip_next(),
                PlatformEvent::MediaPrev => self.engine.skip_previous(),
                PlatformEvent::MediaSeek(ms) => self.engine.seek_to(ms),
                PlatformEvent::AudioNoisy => {
                    if self.settings.pause_on_noisy {
                        self.engine.pause();
                    }
                }
                PlatformEvent::AudioFocusLoss => {
                    if self.settings.handle_audio_focus {
                        self.engine.pause();
                    }
                }
                PlatformEvent::PermissionUpdated => {
                    if self.platform.has_permission(PermissionKind::Audio) {
                        self.trigger_local_scan();
                    }
                }
                PlatformEvent::OpenNowPlayingIntent => {
                    self.pending_open_now_playing_until =
                        Some(Instant::now() + OPEN_NOW_PLAYING_TIMEOUT);
                    ctx.request_repaint();
                }
                PlatformEvent::AppResumed => {
                    self.dark_mode = match self.settings.theme_mode {
                        ThemeMode::System => self.platform.is_system_dark_mode(),
                        ThemeMode::Light => false,
                        ThemeMode::Dark => true,
                    };
                    self.system_dynamic_palette = self.platform.system_dynamic_palette();
                    self.lang = self
                        .language_option
                        .resolve(&self.platform.system_locale_tag());
                    if self.app_was_stopped {
                        self.app_was_stopped = false;
                        if matches!(self.current_route(), Route::Root)
                            && self.bottom_tab == BusicBottomTab::Home
                            && !self.show_now_playing
                            && self.pending_open_now_playing_until.is_none()
                        {
                            self.home_entrance_epoch = self.home_entrance_epoch.wrapping_add(1);
                        }
                    }
                }
                PlatformEvent::SystemThemeChanged => {
                    self.dark_mode = match self.settings.theme_mode {
                        ThemeMode::System => self.platform.is_system_dark_mode(),
                        ThemeMode::Light => false,
                        ThemeMode::Dark => true,
                    };
                    self.system_dynamic_palette = self.platform.system_dynamic_palette();
                }
                PlatformEvent::AppStopped => {
                    self.app_was_stopped = true;
                    self.pending_open_now_playing_until = None;
                    self.flush_persistence();
                }
                PlatformEvent::BackPressed => {
                    self.pending_open_now_playing_until = None;
                    if !self.go_back() {
                        self.platform.move_task_to_back();
                    }
                }
                PlatformEvent::ImeTextChanged {
                    text,
                    sel_start,
                    sel_end,
                    dismissed,
                } => {
                    ctx.data_mut(|d| {
                        let mut ev = d
                            .get_temp::<ImeFrameEvents>(ime_events_id())
                            .unwrap_or_default();
                        ev.pending_text = Some((text, sel_start, sel_end));
                        if dismissed {
                            ev.dismissed = true;
                        }
                        d.insert_temp(ime_events_id(), ev);
                    });
                    ctx.request_repaint();
                }
                PlatformEvent::ImeAction(_action) => {
                    ctx.data_mut(|d| {
                        let mut ev = d
                            .get_temp::<ImeFrameEvents>(ime_events_id())
                            .unwrap_or_default();
                        ev.submit_pressed = true;
                        d.insert_temp(ime_events_id(), ev);
                    });
                    ctx.request_repaint();
                }
                PlatformEvent::ImeVisibilityChanged(visible) => {
                    self.ime_visible = visible;
                    ctx.data_mut(|d| {
                        d.insert_temp(ime_visible_id(), visible);
                        if !visible {
                            let mut ev = d
                                .get_temp::<ImeFrameEvents>(ime_events_id())
                                .unwrap_or_default();
                            ev.dismissed = true;
                            d.insert_temp(ime_events_id(), ev);
                        }
                    });
                    ctx.request_repaint();
                }
                PlatformEvent::InsetsChangedPx {
                    top,
                    bottom,
                    left,
                    right,
                    ime_bottom,
                } => {
                    let ppp = ctx.pixels_per_point().max(1.0);
                    self.insets = SafeInsets {
                        top: top as f32 / ppp,
                        bottom: bottom as f32 / ppp,
                        left: left as f32 / ppp,
                        right: right as f32 / ppp,
                        ime_bottom: ime_bottom as f32 / ppp,
                    };
                    ctx.request_repaint();
                }
            }
        }

        if self.insets.top == 0.0 && self.insets.bottom == 0.0 {
            let (t, b, l, r, ime_b) = self.platform.safe_insets_px();
            if t > 0 || b > 0 || ime_b > 0 {
                let ppp = ctx.pixels_per_point().max(1.0);
                self.insets = SafeInsets {
                    top: t as f32 / ppp,
                    bottom: b as f32 / ppp,
                    left: l as f32 / ppp,
                    right: r as f32 / ppp,
                    ime_bottom: ime_b as f32 / ppp,
                };
            }
        }
        ctx.data_mut(|d| {
            d.insert_temp(ime_bottom_id(), self.insets.ime_bottom);
            d.insert_temp(top_inset_id(), self.insets.top);
        });

        let mut running_prev_track = self.playback.current_track.clone();
        let mut running_prev_badge = self.playback.format_badge.clone();
        let mut running_prev_pos_ms = self.playback.position_ms;
        let mut running_prev_dur_ms = self.playback.duration_ms;

        let snap_ver = self.engine.snapshot_version();
        if snap_ver != self.last_playback_snapshot_ver {
            self.playback = self.engine.snapshot();
            self.last_playback_snapshot_ver = snap_ver;
        } else {
            self.playback.position_ms = self.engine.live_position_ms();
        }
        self.stem_status = LiveStemController::global().status();
        let mut woke_state = false;
        for evt in self.engine.drain_events() {
            woke_state = true;
            match evt {
                EngineEvent::TrackChanged {
                    track,
                    auto_transition,
                    automix,
                } => {
                    self.active_transition = None;
                    if auto_transition
                        && automix
                        && let Some(from_track) = running_prev_track.take()
                        && from_track.id != track.id
                    {
                        let from_dur = running_prev_dur_ms.max(from_track.duration_ms).max(1);
                        let from_progress =
                            (running_prev_pos_ms.max(0) as f32 / from_dur as f32).clamp(0.0, 1.0);
                        self.automix_visual_transition = Some(AutoMixVisualTransition {
                            from_track,
                            from_format_badge: running_prev_badge.clone(),
                            from_progress,
                            to_track_id: track.id.clone(),
                            started_at: Instant::now(),
                        });
                    } else {
                        self.automix_visual_transition = None;
                    }
                    running_prev_track = Some(track.clone());
                    running_prev_badge.clear();
                    running_prev_pos_ms = 0;
                    running_prev_dur_ms = track.duration_ms;
                    self.record_recent(&track.id);
                    self.ensure_lyrics_for_track(&track, false);
                    if auto_transition && self.sleep_timer.stop_after_current_track {
                        self.engine.pause();
                        self.set_sleep_timer(SleepTimerOption::Off);
                        self.show_toast(
                            self.t(
                                "定时关闭：播完当前歌曲已暂停",
                                "Sleep timer: paused after track",
                            )
                            .to_string(),
                        );
                    }
                }
                EngineEvent::TransitionStarted(info) => {
                    if !info.next_track_id.is_empty()
                        && let Some(next_track) = self
                            .playback
                            .queue
                            .iter()
                            .find(|t| t.id == info.next_track_id)
                            .cloned()
                    {
                        let _ = self.artwork.get_or_load(
                            next_track.album_art_uri.as_deref(),
                            Some(next_track.uri.as_str()),
                            next_track.file_path.as_deref(),
                            ctx,
                        );
                    }
                    let now = Instant::now();
                    let dur = Duration::from_millis(info.duration_ms.max(200));
                    self.active_transition = Some(ActiveTransition {
                        info,
                        started_at: now,
                        until: now + dur,
                    });
                    ctx.request_repaint();
                }
                EngineEvent::TransitionEnded => {
                    self.active_transition = None;
                    ctx.request_repaint();
                }
                EngineEvent::PlaybackStateChanged { .. } => {}
                EngineEvent::Error(msg) => {
                    self.show_toast(msg);
                }
            }
        }

        if let Some(track) = self.playback.current_track.clone() {
            if self.current_lyrics_track_id.as_deref() != Some(&track.id) {
                self.ensure_lyrics_for_track(&track, false);
            }
        }

        if self.fulfill_pending_open_now_playing(Instant::now()) {
            woke_state = true;
        }

        if let Some(tr) = &self.active_transition {
            if self.playback.is_playing && Instant::now() >= tr.until + Duration::from_millis(400) {
                self.active_transition = None;
            }
        }
        if let Some(vtr) = &self.automix_visual_transition {
            let expired = vtr.elapsed_secs(Instant::now())
                >= crate::ui::motion::AUTOMIX_VISUAL_TOTAL_DURATION_S;
            let mismatched = self.playback.current_track.as_ref().map(|t| t.id.as_str())
                != Some(vtr.to_track_id.as_str());
            if expired || mismatched {
                self.automix_visual_transition = None;
            }
        }

        if let Some(end) = self.sleep_timer_end {
            let now = Instant::now();
            if now >= end {
                self.engine.pause();
                self.set_sleep_timer(SleepTimerOption::Off);
                self.show_toast(
                    self.t("定时关闭已生效，播放已暂停", "Sleep timer ended")
                        .to_string(),
                );
            } else {
                self.sleep_timer.remaining_seconds = (end - now).as_secs() as i32;
            }
        }

        while let Ok(msg) = self.rx.try_recv() {
            self.handle_worker_event(msg, ctx);
            woke_state = true;
        }

        if self.artwork.poll(ctx) {
            woke_state = true;
        }
        if woke_state {
            ctx.request_repaint();
        }

        if self.show_netease_login_dialog
            && (self.netease_login_ui.tab == NeteaseLoginTab::Qr
                || self.netease_login_ui.tab == NeteaseLoginTab::App)
        {
            if let Some(key) = self.netease_login_ui.qr_key.clone() {
                if self.netease_login_ui.last_poll.elapsed() >= Duration::from_millis(2200) {
                    self.netease_login_ui.last_poll = Instant::now();
                    let tx = self.tx.clone();
                    std::thread::spawn(move || {
                        if let Ok(res) = NeteaseClient::global().check_qr_status(&key) {
                            let _ = tx.send(WorkerEvent::NeteaseQrPoll(res.state));
                        }
                    });
                }
            }
        }
        if self.show_qq_account_dialog && self.qq_session.is_none() {
            if let Some(qr) = self.qq_login_ui.qr_code.clone() {
                if self.qq_login_ui.last_poll.elapsed() >= Duration::from_millis(2200) {
                    self.qq_login_ui.last_poll = Instant::now();
                    let method = self.qq_login_ui.method;
                    let tx = self.tx.clone();
                    std::thread::spawn(move || {
                        if let Ok(check) = qqmusic::check_qr(&qr) {
                            let _ = tx.send(WorkerEvent::QqQrPoll { method, check });
                        }
                    });
                }
            }
        }

        if let Some((_, expires)) = &self.toast {
            if Instant::now() >= *expires {
                self.toast = None;
            }
        }

        self.sync_media_notification_if_needed(ctx);

        if self.state_dirty && self.last_state_save.elapsed() >= Duration::from_secs(2) {
            self.flush_persistence();
        } else if self.playback.is_playing
            && self.last_playback_save.elapsed() >= Duration::from_secs(12)
        {
            self.flush_persistence();
        }

        let on_home = matches!(self.current_route(), Route::Root)
            && self.bottom_tab == BusicBottomTab::Home
            && !self.show_now_playing;

        if self.automix_visual_transition.is_some() {
            ctx.request_repaint();
        } else if self.playback.is_playing
            || self.playback.is_buffering
            || self.has_pending_async_work()
            || on_home
            || Instant::now() < self.splash_until
            || self.show_netease_login_dialog
            || self.show_qq_account_dialog
            || self.toast.is_some()
        {
            let interval = if self.playback.is_playing || on_home {
                Duration::from_millis(16)
            } else {
                Duration::from_millis(100)
            };
            ctx.request_repaint_after(interval);
        }
    }

    /// Consumes a queued media-control launch request once onboarding is complete and a current
    /// track is available (clearing it automatically after the timeout if no track loads).
    fn fulfill_pending_open_now_playing(&mut self, now: Instant) -> bool {
        let Some(deadline) = self.pending_open_now_playing_until else {
            return false;
        };
        if now >= deadline {
            self.pending_open_now_playing_until = None;
            return false;
        }
        if !self.has_completed_onboarding {
            return false;
        }
        let Some(track) = self.playback.current_track.clone() else {
            return false;
        };
        self.pending_open_now_playing_until = None;
        self.show_now_playing = true;
        self.show_now_playing_menu = false;
        self.show_queue_sheet = false;
        self.show_sleep_timer_sheet = false;
        self.show_stem_mixer_sheet = false;
        self.show_lyrics_settings_sheet = false;
        self.show_lyrics_search_sheet = false;
        self.splash_until = self.splash_until.min(now);
        self.ensure_lyrics_for_track(&track, false);
        true
    }

    pub fn has_pending_async_work(&self) -> bool {
        self.local_scanning
            || self.netease_loading
            || self.qq_loading
            || self.online_search_loading
            || self.lyrics_loading
            || self.lyrics_search_loading
            || self.pending_open_now_playing_until.is_some()
            || !self.netease_playlist_loading.is_empty()
            || !self.netease_album_loading.is_empty()
            || !self.qq_playlist_loading.is_empty()
    }

    fn handle_worker_event(&mut self, evt: WorkerEvent, ctx: &Context) {
        match evt {
            WorkerEvent::LocalScanFinished(tracks) => {
                self.local_tracks = tracks;
                self.local_scanning = false;
            }
            WorkerEvent::OnlineSourceTracks {
                source,
                tracks,
                error,
            } => {
                if let Some(slot) = self.online_sources.iter_mut().find(|s| s.id == source.id) {
                    *slot = source.clone();
                }
                self.online_source_tracks.insert(source.id, tracks);
                self.mark_dirty();
                if let Some(err) = error {
                    self.show_toast(err);
                }
            }
            WorkerEvent::NeteaseDiscovery { recommend, albums } => {
                self.netease_recommend_playlists = recommend;
                self.netease_home_albums = albums;
                self.mark_dirty();
            }
            WorkerEvent::NeteaseAccountLoaded {
                account,
                playlists,
                liked_ids,
                daily,
            } => {
                self.netease_loading = false;
                self.netease_account = account;
                self.netease_playlists = playlists;
                self.netease_liked_ids = liked_ids;
                self.netease_daily_tracks = daily;
                self.mark_dirty();
            }
            WorkerEvent::NeteasePlaylistTracks {
                playlist_id,
                tracks,
            } => {
                self.netease_playlist_loading.remove(&playlist_id);
                self.netease_playlist_errors.remove(&playlist_id);
                self.netease_playlist_cache.insert(playlist_id, tracks);
            }
            WorkerEvent::NeteasePlaylistError { playlist_id, error } => {
                self.netease_playlist_loading.remove(&playlist_id);
                self.netease_playlist_errors
                    .insert(playlist_id, error.clone());
                self.show_toast(error);
            }
            WorkerEvent::NeteaseAlbumTracks { album_id, tracks } => {
                self.netease_album_loading.remove(&album_id);
                self.netease_album_errors.remove(&album_id);
                self.netease_album_cache.insert(album_id, tracks);
            }
            WorkerEvent::NeteaseAlbumError { album_id, error } => {
                self.netease_album_loading.remove(&album_id);
                self.netease_album_errors.insert(album_id, error.clone());
                self.show_toast(error);
            }
            WorkerEvent::NeteaseQrReady {
                key,
                url,
                width,
                height,
                rgba,
                png,
            } => {
                self.netease_login_ui.qr_loading = false;
                self.netease_login_ui.qr_key = Some(key);
                self.netease_login_ui.qr_url = Some(url);
                self.netease_login_ui.qr_png = Some(png);
                self.netease_login_ui.qr_texture = Some(ArtworkCache::load_rgba_texture(
                    ctx, "ncm_qr", width, height, &rgba,
                ));
                self.netease_login_ui.qr_status = self
                    .t(
                        "请使用网易云音乐 App 扫码登录",
                        "Scan with NetEase Cloud Music",
                    )
                    .to_string();
                self.netease_login_ui.last_poll = Instant::now();
            }
            WorkerEvent::NeteaseQrPoll(st) => match st {
                NeteaseQrState::Waiting => {
                    self.netease_login_ui.qr_status =
                        self.t("等待扫码…", "Waiting for scan…").to_string();
                }
                NeteaseQrState::Scanned => {
                    self.netease_login_ui.qr_status = self
                        .t("已扫码，请在手机上确认登录", "Scanned, confirm on phone")
                        .to_string();
                }
                NeteaseQrState::Expired => {
                    self.netease_login_ui.qr_status = self
                        .t("二维码已过期，点击刷新", "QR expired, tap Refresh")
                        .to_string();
                    self.netease_login_ui.qr_key = None;
                }
                NeteaseQrState::Confirmed => {
                    self.close_netease_login_dialog();
                    self.mark_dirty();
                    self.refresh_netease_account();
                    self.show_toast(
                        self.t("网易云音乐登录成功", "Signed in to NetEase")
                            .to_string(),
                    );
                }
            },
            WorkerEvent::NeteaseCookieLoginResult(res) => {
                self.netease_login_ui.cookie_busy = false;
                match res {
                    Ok(acc) => {
                        self.close_netease_login_dialog();
                        self.netease_account = Some(acc);
                        self.mark_dirty();
                        self.refresh_netease_account();
                        self.show_toast(
                            self.t("Cookie 登录成功", "Cookie login succeeded")
                                .to_string(),
                        );
                    }
                    Err(err) => {
                        self.netease_login_ui.error = Some(err);
                    }
                }
            }
            WorkerEvent::NeteaseError(err) => {
                self.netease_loading = false;
                self.netease_login_ui.qr_loading = false;
                self.netease_login_ui.error = Some(err.clone());
                self.show_toast(err);
            }
            WorkerEvent::QqQrReady {
                qr,
                width,
                height,
                rgba,
                png,
            } => {
                self.qq_login_ui.qr_loading = false;
                self.qq_login_ui.qr_code = Some(qr);
                self.qq_login_ui.qr_png = Some(png);
                self.qq_login_ui.qr_texture = Some(ArtworkCache::load_rgba_texture(
                    ctx, "qq_qr", width, height, &rgba,
                ));
                self.qq_login_ui.qr_status = match self.qq_login_ui.method {
                    QqMusicLoginMethod::Qq => self
                        .t("请使用手机 QQ 扫码登录", "Scan with Mobile QQ")
                        .to_string(),
                    QqMusicLoginMethod::Wechat => {
                        self.t("请使用微信扫码登录", "Scan with WeChat").to_string()
                    }
                };
                self.qq_login_ui.last_poll = Instant::now();
            }
            WorkerEvent::QqQrPoll { method, check } => {
                if method != self.qq_login_ui.method {
                    return;
                }
                match check {
                    QqMusicQrCheck::Waiting => {}
                    QqMusicQrCheck::Scanned => {
                        self.qq_login_ui.qr_status = self
                            .t("已扫码，请在客户端确认登录", "Scanned, please confirm")
                            .to_string();
                    }
                    QqMusicQrCheck::Expired => {
                        self.qq_login_ui.qr_status = self
                            .t("二维码已过期，请刷新", "QR expired, please refresh")
                            .to_string();
                        self.qq_login_ui.qr_code = None;
                    }
                    QqMusicQrCheck::Canceled => {
                        self.qq_login_ui.qr_status = self
                            .t("已取消登录，可刷新重试", "Login canceled")
                            .to_string();
                        self.qq_login_ui.qr_code = None;
                    }
                    QqMusicQrCheck::Confirmed(session) => {
                        let _ = self.persistence.save_qq_session(&session);
                        self.engine.set_qq_session(Some(session.clone()));
                        self.qq_session = Some(session);
                        self.close_qq_account_dialog();
                        self.refresh_qq_playlists();
                        self.show_toast(
                            self.t("QQ 音乐登录成功", "Signed in to QQ Music")
                                .to_string(),
                        );
                    }
                }
            }
            WorkerEvent::QqPlaylistsLoaded {
                playlists,
                liked_ids,
            } => {
                self.qq_loading = false;
                self.qq_playlists = playlists;
                self.qq_liked_ids = liked_ids.into_iter().collect();
                if self.qq_selected_dir_id.is_none() {
                    if let Some(first) = self.qq_playlists.first().cloned() {
                        self.load_qq_playlist_tracks(first);
                    }
                }
            }
            WorkerEvent::QqPlaylistTracks { dir_id, tracks } => {
                self.qq_playlist_loading.remove(&dir_id);
                self.qq_playlist_errors.remove(&dir_id);
                self.qq_playlist_cache.insert(dir_id, tracks);
            }
            WorkerEvent::QqPlaylistError { dir_id, error } => {
                self.qq_playlist_loading.remove(&dir_id);
                self.qq_playlist_errors.insert(dir_id, error.clone());
                self.show_toast(error);
            }
            WorkerEvent::QqActionDone(msg) => {
                self.show_toast(msg);
            }
            WorkerEvent::QqError(err) => {
                self.qq_loading = false;
                self.qq_login_ui.qr_loading = false;
                self.qq_login_ui.error = Some(err.clone());
                self.show_toast(err);
            }
            WorkerEvent::OnlineSearchDone { query, tracks } => {
                if self.search_query.trim() == query {
                    self.online_search_results = tracks;
                    self.online_search_loading = false;
                }
            }
            WorkerEvent::LyricsLoaded { track_id, lyrics } => {
                if self.current_lyrics_track_id.as_deref() == Some(track_id.as_str()) {
                    self.current_lyrics = lyrics;
                    self.lyrics_loading = false;
                    self.clear_lyrics_selection();
                }
            }
            WorkerEvent::LyricsSearchDone(list) => {
                self.lyrics_search_results = list;
                self.lyrics_search_loading = false;
            }
            WorkerEvent::TracksHydrated {
                requested_ids,
                tracks,
            } => {
                for id in requested_ids {
                    self.hydrating_track_ids.remove(&id);
                }
                if !tracks.is_empty() {
                    for t in tracks {
                        self.cached_tracks.insert(t.id.clone(), t.clone());
                        for pl in &mut self.user_playlists {
                            if pl.track_ids.iter().any(|id| id == &t.id)
                                && !pl.tracks.iter().any(|ex| ex.id == t.id)
                            {
                                pl.tracks.push(t.clone());
                            }
                        }
                    }
                    self.mark_dirty();
                }
            }
            WorkerEvent::Toast(msg) => {
                self.show_toast(msg);
            }
        }
    }

    fn sync_media_notification_if_needed(&mut self, ctx: &Context) {
        let Some(track) = self.playback.current_track.as_ref() else {
            return;
        };
        let artwork_path = self
            .artwork
            .cached_disk_path(
                track.album_art_uri.as_deref(),
                Some(&track.uri),
                track.file_path.as_deref(),
                ctx,
            )
            .unwrap_or_default();
        let allow_start_service = !self.app_was_stopped || self.playback.is_playing;
        let payload = self.media_sync.lock().ok().and_then(|mut tracker| {
            tracker.plan_sync(
                &self.playback,
                self.last_playback_snapshot_ver,
                artwork_path,
                Some((
                    self.settings.pause_on_noisy,
                    self.settings.handle_audio_focus,
                )),
                allow_start_service,
                Instant::now(),
            )
        });
        if let Some(payload) = payload {
            self.platform.sync_media_notification(&payload);
        }
    }
}

pub fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[test]
    fn worker_sender_wakes_ui_on_every_sent_event() {
        let (raw_tx, rx) = mpsc::channel();
        let wakes = Arc::new(AtomicUsize::new(0));
        let wakes_cb = Arc::clone(&wakes);
        let tx = WorkerSender::with_waker(
            raw_tx,
            Arc::new(move || {
                wakes_cb.fetch_add(1, Ordering::SeqCst);
            }),
        );

        assert!(
            tx.send(WorkerEvent::NeteasePlaylistTracks {
                playlist_id: 1001,
                tracks: Vec::new(),
            })
            .is_ok()
        );
        assert!(
            tx.send(WorkerEvent::NeteasePlaylistError {
                playlist_id: 1002,
                error: "timeout".to_string(),
            })
            .is_ok()
        );
        assert_eq!(wakes.load(Ordering::SeqCst), 2);
        assert!(matches!(
            rx.try_recv(),
            Ok(WorkerEvent::NeteasePlaylistTracks {
                playlist_id: 1001,
                ..
            })
        ));
        assert!(matches!(
            rx.try_recv(),
            Ok(WorkerEvent::NeteasePlaylistError {
                playlist_id: 1002,
                ..
            })
        ));

        drop(rx);
        assert!(tx.send(WorkerEvent::Toast("dropped".to_string())).is_err());
        assert_eq!(wakes.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn user_playlist_resolves_mixed_cloud_tracks_after_clearing_transient_caches() {
        let mut state = BusicState::new(crate::platform::desktop::DesktopPlatform::new());
        let pl_id = state
            .create_user_playlist("Mixed Cloud".to_string())
            .expect("playlist created");

        let qq_track = AudioTrack {
            id: "qq_004P4xu52GNjxQ".to_string(),
            title: "QQ Song".to_string(),
            artist: "Artist A".to_string(),
            album: "Album A".to_string(),
            uri: "qqmusic://song/004P4xu52GNjxQ".to_string(),
            album_art_uri: None,
            duration_ms: 210_000,
            folder_name: String::new(),
            folder_path: String::new(),
            format_badge: "QQ".to_string(),
            is_lossless: false,
            is_hi_res: false,
            source: TrackSource::QqMusic,
            source_id: Some("1001".to_string()),
            netease_song_id: None,
            date_added_sec: 0,
            file_path: None,
        };
        let ncm_track = AudioTrack {
            id: "ncm_3472184904".to_string(),
            title: "Cloud Song".to_string(),
            artist: "Artist B".to_string(),
            album: "Album B".to_string(),
            uri: "netease://song/3472184904".to_string(),
            album_art_uri: None,
            duration_ms: 195_000,
            folder_name: String::new(),
            folder_path: String::new(),
            format_badge: "NCM".to_string(),
            is_lossless: false,
            is_hi_res: false,
            source: TrackSource::Netease,
            source_id: Some("netease".to_string()),
            netease_song_id: Some(3472184904),
            date_added_sec: 0,
            file_path: None,
        };

        state.add_track_to_playlist(&pl_id, &qq_track);
        state.add_track_to_playlist(&pl_id, &ncm_track);

        // Simulate clearing all transient search / cloud caches and playback queue
        state.online_search_results.clear();
        state.netease_playlist_cache.clear();
        state.netease_album_cache.clear();
        state.qq_playlist_cache.clear();
        state.playback.queue.clear();

        let pl = state
            .user_playlists
            .iter()
            .find(|p| p.id == pl_id)
            .cloned()
            .expect("playlist exists");
        let resolved = state.resolve_playlist_tracks(&pl);
        assert_eq!(resolved.len(), 2);
        assert_eq!(resolved[0].id, "qq_004P4xu52GNjxQ");
        assert_eq!(resolved[1].id, "ncm_3472184904");
        assert_eq!(resolved[0].source, TrackSource::QqMusic);
        assert_eq!(resolved[1].source, TrackSource::Netease);
    }

    #[test]
    fn pending_open_now_playing_waits_for_track_and_expires_after_timeout() {
        let mut state = BusicState::new(crate::platform::desktop::DesktopPlatform::new());
        state.has_completed_onboarding = true;
        state.playback.current_track = None;
        state.current_lyrics_track_id = Some("local_1".to_string());
        state.lyrics_loading = true;
        let t0 = Instant::now();
        state.pending_open_now_playing_until = Some(t0 + OPEN_NOW_PLAYING_TIMEOUT);

        // Cold start before current_track is restored: keep waiting.
        assert!(!state.fulfill_pending_open_now_playing(t0 + Duration::from_millis(50)));
        assert!(!state.show_now_playing);
        assert!(state.pending_open_now_playing_until.is_some());

        // Track arrives while onboarding is incomplete: keep waiting.
        state.has_completed_onboarding = false;
        state.playback.current_track = Some(AudioTrack {
            id: "local_1".to_string(),
            title: "Song".to_string(),
            artist: "Artist".to_string(),
            album: "Album".to_string(),
            uri: "file:///nonexistent_song.mp3".to_string(),
            album_art_uri: None,
            duration_ms: 120_000,
            folder_name: String::new(),
            folder_path: String::new(),
            format_badge: "MP3".to_string(),
            is_lossless: false,
            is_hi_res: false,
            source: TrackSource::Local,
            source_id: None,
            netease_song_id: None,
            date_added_sec: 0,
            file_path: None,
        });
        assert!(!state.fulfill_pending_open_now_playing(t0 + Duration::from_millis(80)));
        assert!(!state.show_now_playing);

        // Onboarding done + track available: opens Now Playing, dismisses modal sheet, consumes request.
        state.has_completed_onboarding = true;
        state.show_queue_sheet = true;
        let fulfill_t = t0 + Duration::from_millis(120);
        assert!(state.fulfill_pending_open_now_playing(fulfill_t));
        assert!(state.show_now_playing);
        assert!(!state.show_queue_sheet);
        assert!(state.splash_until <= fulfill_t);
        assert!(state.pending_open_now_playing_until.is_none());

        // Expired request with no track is dropped cleanly.
        state.show_now_playing = false;
        state.playback.current_track = None;
        state.pending_open_now_playing_until = Some(t0 + OPEN_NOW_PLAYING_TIMEOUT);
        assert!(!state.fulfill_pending_open_now_playing(t0 + OPEN_NOW_PLAYING_TIMEOUT));
        assert!(!state.show_now_playing);
        assert!(state.pending_open_now_playing_until.is_none());
    }

    #[test]
    fn media_sync_tracker_detects_seeks_rejects_stale_versions_and_skips_paused_churn() {
        let mut tracker = MediaSyncTracker::new(true, true);
        let t0 = Instant::now();
        let make_track = |id: &str, dur: i64| AudioTrack {
            id: id.to_string(),
            title: format!("Title {id}"),
            artist: "Artist".to_string(),
            album: "Album".to_string(),
            uri: format!("file:///{id}.mp3"),
            album_art_uri: None,
            duration_ms: dur,
            folder_name: String::new(),
            folder_path: String::new(),
            format_badge: "MP3".to_string(),
            is_lossless: false,
            is_hi_res: false,
            source: TrackSource::Local,
            source_id: None,
            netease_song_id: None,
            date_added_sec: 0,
            file_path: None,
        };

        let mut snap = PlaybackSnapshot {
            current_track: Some(make_track("a", 200_000)),
            is_playing: false,
            position_ms: 10_000,
            duration_ms: 0,
            seek_generation: 1,
            ..Default::default()
        };

        // Background paused snapshot before service has ever started is skipped without poisoning state.
        assert!(
            tracker
                .plan_sync(&snap, 1, String::new(), None, false, t0)
                .is_none()
        );

        // Foreground initial sync succeeds and falls back to track.duration_ms.
        let p1 = tracker
            .plan_sync(&snap, 1, "/cache/a.img".to_string(), None, true, t0)
            .expect("initial sync");
        assert_eq!(p1.seq, 1);
        assert_eq!(p1.duration_ms, 200_000);
        assert_eq!(p1.position_ms, 10_000);

        // No periodic churn while paused even after 30s.
        assert!(
            tracker
                .plan_sync(
                    &snap,
                    1,
                    "/cache/a.img".to_string(),
                    None,
                    true,
                    t0 + Duration::from_secs(30)
                )
                .is_none()
        );

        // Seeking while paused syncs immediately, even with empty artwork_path from background engine.
        snap.position_ms = 95_000;
        snap.seek_generation = 2;
        let p2 = tracker
            .plan_sync(
                &snap,
                2,
                String::new(),
                None,
                false,
                t0 + Duration::from_secs(30) + Duration::from_millis(20),
            )
            .expect("paused seek sync");
        assert_eq!(p2.seq, 2);
        assert_eq!(p2.position_ms, 95_000);
        assert_eq!(p2.artwork_path, "/cache/a.img");

        // Stale UI snapshot version cannot overwrite the newer seek.
        snap.position_ms = 10_000;
        snap.seek_generation = 1;
        assert!(
            tracker
                .plan_sync(
                    &snap,
                    1,
                    "/cache/a.img".to_string(),
                    None,
                    true,
                    t0 + Duration::from_secs(31)
                )
                .is_none()
        );

        // Playing steadily within drift tolerance does not sync every frame; jumping >= 350ms does.
        snap.is_playing = true;
        snap.position_ms = 95_000;
        snap.seek_generation = 2;
        let t_play = t0 + Duration::from_secs(32);
        let p3 = tracker
            .plan_sync(&snap, 3, "/cache/a.img".to_string(), None, true, t_play)
            .expect("play transition sync");
        assert!(p3.is_playing);

        snap.position_ms = 96_050;
        assert!(
            tracker
                .plan_sync(
                    &snap,
                    3,
                    "/cache/a.img".to_string(),
                    None,
                    true,
                    t_play + Duration::from_secs(1)
                )
                .is_none()
        );

        // Small seek during playback (e.g. 120ms) still syncs immediately via seek_generation.
        snap.position_ms = 96_170;
        snap.seek_generation = 3;
        let p4 = tracker
            .plan_sync(
                &snap,
                4,
                String::new(),
                None,
                true,
                t_play + Duration::from_secs(1),
            )
            .expect("seek_generation triggers immediate sync");
        assert_eq!(p4.position_ms, 96_170);

        // Track switch in background immediately syncs with empty artwork_path (does not leak track a's art).
        snap.current_track = Some(make_track("b", 180_000));
        snap.position_ms = 0;
        snap.duration_ms = 180_000;
        snap.seek_generation = 4;
        let p5 = tracker
            .plan_sync(
                &snap,
                5,
                String::new(),
                None,
                true,
                t_play + Duration::from_secs(2),
            )
            .expect("track switch sync");
        assert_eq!(p5.track_id, "b");
        assert_eq!(p5.position_ms, 0);
        assert!(p5.artwork_path.is_empty());
        assert_eq!(p5.seq, p4.seq + 1);
    }
}
