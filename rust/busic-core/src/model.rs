use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TrackSource {
    #[default]
    Local,
    Online,
    Netease,
    QqMusic,
}

impl TrackSource {
    pub fn online_badge(self) -> Option<&'static str> {
        match self {
            Self::Netease => Some("NCM"),
            Self::QqMusic => Some("QQ"),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum NeteaseQuality {
    Standard,
    #[default]
    Exhigh,
    Lossless,
    Hires,
}

impl NeteaseQuality {
    pub const ALL: [Self; 4] = [Self::Standard, Self::Exhigh, Self::Lossless, Self::Hires];

    pub fn api_level(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Exhigh => "exhigh",
            Self::Lossless => "lossless",
            Self::Hires => "hires",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NeteaseAccount {
    pub user_id: i64,
    pub nickname: String,
    #[serde(default)]
    pub avatar_url: Option<String>,
    #[serde(default)]
    pub vip_type: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NeteasePlaylistMeta {
    pub id: i64,
    pub name: String,
    #[serde(default)]
    pub cover_url: Option<String>,
    #[serde(default)]
    pub track_count: i32,
    #[serde(default)]
    pub creator_name: String,
    #[serde(default)]
    pub is_liked_playlist: bool,
    #[serde(default = "default_true")]
    pub is_created_by_user: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NeteaseAlbumMeta {
    pub id: i64,
    pub name: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub cover_url: Option<String>,
    #[serde(default)]
    pub track_count: i32,
    #[serde(default)]
    pub badge: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum QqMusicLoginMethod {
    #[default]
    Qq,
    Wechat,
}

impl QqMusicLoginMethod {
    pub const ALL: [Self; 2] = [Self::Qq, Self::Wechat];

    pub fn login_type(self) -> i32 {
        match self {
            Self::Qq => 2,
            Self::Wechat => 1,
        }
    }

    pub fn package_name(self) -> &'static str {
        match self {
            Self::Qq => "com.tencent.mobileqq",
            Self::Wechat => "com.tencent.mm",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QqMusicAccount {
    pub id: String,
    pub nickname: String,
    #[serde(default)]
    pub avatar_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QqMusicSession {
    pub account: QqMusicAccount,
    pub music_key: String,
    pub method: QqMusicLoginMethod,
    #[serde(default)]
    pub expires_at_ms: Option<i64>,
    #[serde(default)]
    pub encrypted_uin: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QqMusicPlaylist {
    pub directory_id: i32,
    pub id: i64,
    pub name: String,
    pub count: i32,
}

impl QqMusicPlaylist {
    pub const LIKED_DIRECTORY: i32 = 201;

    pub fn is_liked(&self) -> bool {
        self.directory_id == Self::LIKED_DIRECTORY
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct QqMusicLyric {
    pub text: String,
    pub translation: String,
    pub romaji: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum OnlineSourceKind {
    DirectAudio,
    #[default]
    PlaylistM3u,
    JsonFeed,
}

impl OnlineSourceKind {
    pub const ALL: [Self; 3] = [Self::DirectAudio, Self::PlaylistM3u, Self::JsonFeed];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PlayMode {
    #[default]
    Order,
    Shuffle,
    Single,
}

impl PlayMode {
    pub const ALL: [Self; 3] = [Self::Order, Self::Shuffle, Self::Single];

    pub fn next(self) -> Self {
        match self {
            Self::Order => Self::Shuffle,
            Self::Shuffle => Self::Single,
            Self::Single => Self::Order,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LibrarySubTab {
    #[default]
    Songs,
    Albums,
    Folders,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TrackSortOrder {
    #[default]
    Default,
    Title,
    Artist,
    Duration,
}

impl TrackSortOrder {
    pub fn next(self) -> Self {
        match self {
            Self::Default => Self::Title,
            Self::Title => Self::Artist,
            Self::Artist => Self::Duration,
            Self::Duration => Self::Default,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum BusicBottomTab {
    #[default]
    Home,
    Mine,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SleepTimerOption {
    #[default]
    Off,
    Min15,
    Min30,
    Min45,
    Min60,
    AfterTrack,
}

impl SleepTimerOption {
    pub const ALL: [Self; 6] = [
        Self::Off,
        Self::Min15,
        Self::Min30,
        Self::Min45,
        Self::Min60,
        Self::AfterTrack,
    ];

    pub fn minutes(self) -> Option<i32> {
        match self {
            Self::Off => None,
            Self::Min15 => Some(15),
            Self::Min30 => Some(30),
            Self::Min45 => Some(45),
            Self::Min60 => Some(60),
            Self::AfterTrack => Some(-1),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SleepTimerState {
    pub active_option: SleepTimerOption,
    pub remaining_seconds: i32,
    pub stop_after_current_track: bool,
}

impl SleepTimerState {
    pub fn is_active(&self) -> bool {
        self.stop_after_current_track || self.remaining_seconds > 0
    }

    pub fn badge_text(&self, after_track_label: &str) -> String {
        if self.stop_after_current_track {
            after_track_label.to_string()
        } else if self.remaining_seconds > 0 {
            let mins = self.remaining_seconds / 60;
            let secs = self.remaining_seconds % 60;
            format!("{mins:02}:{secs:02}")
        } else {
            String::new()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RgbColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl RgbColor {
    pub const fn from_hex(hex: u32) -> Self {
        Self {
            r: ((hex >> 16) & 0xFF) as u8,
            g: ((hex >> 8) & 0xFF) as u8,
            b: (hex & 0xFF) as u8,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArtworkPalette {
    pub start: RgbColor,
    pub mid: RgbColor,
    pub end: RgbColor,
    pub accent: RgbColor,
}

const DEFAULT_PALETTES: [ArtworkPalette; 8] = [
    ArtworkPalette {
        start: RgbColor::from_hex(0x2858D6),
        mid: RgbColor::from_hex(0x5D5FEF),
        end: RgbColor::from_hex(0x1A1F3C),
        accent: RgbColor::from_hex(0x8CD6FF),
    },
    ArtworkPalette {
        start: RgbColor::from_hex(0x0096C7),
        mid: RgbColor::from_hex(0x3E7CB1),
        end: RgbColor::from_hex(0x15294B),
        accent: RgbColor::from_hex(0xFF88B0),
    },
    ArtworkPalette {
        start: RgbColor::from_hex(0x0F9B8E),
        mid: RgbColor::from_hex(0x266D8A),
        end: RgbColor::from_hex(0x102A43),
        accent: RgbColor::from_hex(0xA8FFCE),
    },
    ArtworkPalette {
        start: RgbColor::from_hex(0xD96B43),
        mid: RgbColor::from_hex(0xB5483A),
        end: RgbColor::from_hex(0x3E1C28),
        accent: RgbColor::from_hex(0xFFE1A8),
    },
    ArtworkPalette {
        start: RgbColor::from_hex(0x5B6CE2),
        mid: RgbColor::from_hex(0x7B4CC9),
        end: RgbColor::from_hex(0x21183D),
        accent: RgbColor::from_hex(0x9BE7FF),
    },
    ArtworkPalette {
        start: RgbColor::from_hex(0x2D6A4F),
        mid: RgbColor::from_hex(0x40916C),
        end: RgbColor::from_hex(0x1B4332),
        accent: RgbColor::from_hex(0xD8F3DC),
    },
    ArtworkPalette {
        start: RgbColor::from_hex(0x8C4A32),
        mid: RgbColor::from_hex(0xC97B4B),
        end: RgbColor::from_hex(0x2E1B16),
        accent: RgbColor::from_hex(0xFFE5C2),
    },
    ArtworkPalette {
        start: RgbColor::from_hex(0x43536B),
        mid: RgbColor::from_hex(0x2D3C54),
        end: RgbColor::from_hex(0x161E2B),
        accent: RgbColor::from_hex(0x94C5F8),
    },
];

pub fn palette_for_seed(seed: &str) -> ArtworkPalette {
    let mut hash: i32 = 0;
    for unit in seed.encode_utf16() {
        hash = hash.wrapping_mul(31).wrapping_add(unit as i32);
    }
    let idx = (hash.unsigned_abs() as usize) % DEFAULT_PALETTES.len();
    DEFAULT_PALETTES[idx]
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioTrack {
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub album: String,
    pub uri: String,
    #[serde(default)]
    pub album_art_uri: Option<String>,
    #[serde(default)]
    pub duration_ms: i64,
    #[serde(default)]
    pub folder_name: String,
    #[serde(default)]
    pub folder_path: String,
    #[serde(default = "default_audio_badge")]
    pub format_badge: String,
    #[serde(default)]
    pub is_lossless: bool,
    #[serde(default)]
    pub is_hi_res: bool,
    #[serde(default)]
    pub source: TrackSource,
    #[serde(default)]
    pub source_id: Option<String>,
    #[serde(default)]
    pub netease_song_id: Option<i64>,
    #[serde(default)]
    pub date_added_sec: i64,
    /// Optional real filesystem path for Android MediaStore entries (used for local sidecar lyrics & folder covers).
    #[serde(default)]
    pub file_path: Option<String>,
}

fn default_audio_badge() -> String {
    "Audio".to_string()
}

fn default_true() -> bool {
    true
}

impl AudioTrack {
    pub fn qq_music_song_id(&self) -> Option<i64> {
        if self.source == TrackSource::QqMusic {
            self.source_id
                .as_deref()
                .and_then(|s| s.parse::<i64>().ok())
                .filter(|&id| id > 0)
        } else {
            None
        }
    }

    pub fn to_lyric_binding(&self) -> Option<LyricBinding> {
        match self.source {
            TrackSource::Netease => {
                self.netease_song_id
                    .filter(|&id| id > 0)
                    .map(|song_id| LyricBinding {
                        source: TrackSource::Netease,
                        song_id,
                    })
            }
            TrackSource::QqMusic => self.qq_music_song_id().map(|song_id| LyricBinding {
                source: TrackSource::QqMusic,
                song_id,
            }),
            _ => None,
        }
    }

    pub fn duration_text(&self) -> String {
        format_duration_ms(self.duration_ms)
    }

    pub fn palette(&self) -> ArtworkPalette {
        palette_for_seed(&format!("{}|{}|{}", self.album, self.artist, self.title))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlbumGroup {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub tracks: Vec<AudioTrack>,
    pub badge: String,
    pub source: TrackSource,
    pub is_hi_res: bool,
    pub album_art_uri: Option<String>,
    pub palette: ArtworkPalette,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderGroup {
    pub name: String,
    pub path: String,
    pub tracks: Vec<AudioTrack>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OnlineSourceConfig {
    pub id: String,
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub kind: OnlineSourceKind,
    #[serde(default)]
    pub track_count: i32,
    #[serde(default)]
    pub last_synced_epoch_ms: i64,
    #[serde(default)]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserPlaylist {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub track_ids: Vec<String>,
    /// Embedded track snapshots so cloud/search tracks remain resolvable across restarts
    /// even when transient search results or cloud playlist caches are cleared.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tracks: Vec<AudioTrack>,
    #[serde(default)]
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ThemeColorSource {
    /// Android Material You dynamic color scheme derived from the system wallpaper (default).
    #[default]
    Wallpaper,
    /// Dynamic Material 3 tonal palette extracted from the currently playing track's cover art.
    Artwork,
    /// Fixed Material 3 preset seed color.
    Preset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Md3ColorSeed {
    #[default]
    Indigo,
    Coral,
    Mint,
    Ocean,
    Amber,
}

impl Md3ColorSeed {
    pub const ALL: [Self; 5] = [
        Self::Indigo,
        Self::Coral,
        Self::Mint,
        Self::Ocean,
        Self::Amber,
    ];

    pub const fn seed_rgb(self) -> [u8; 3] {
        match self {
            // Canonical Material Design 3 baseline seed hues (calm HCT Tonal Spot)
            Self::Indigo => [65, 95, 145], // MD3 Baseline Blue (#415F91)
            Self::Coral => [143, 76, 56],  // MD3 Terracotta (#8F4C38)
            Self::Mint => [59, 105, 57],   // MD3 Sage Green (#3B6939)
            Self::Ocean => [0, 106, 106],  // MD3 Teal (#006A6A)
            Self::Amber => [125, 87, 0],   // MD3 Warm Amber (#7D5700)
        }
    }

    pub const fn label_zh(self) -> &'static str {
        match self {
            Self::Indigo => "海雾靛蓝",
            Self::Coral => "陶土珊瑚",
            Self::Mint => "森野青绿",
            Self::Ocean => "静谧青瓷",
            Self::Amber => "暖金琥珀",
        }
    }

    pub const fn label_en(self) -> &'static str {
        match self {
            Self::Indigo => "Blue",
            Self::Coral => "Terracotta",
            Self::Mint => "Sage",
            Self::Ocean => "Teal",
            Self::Amber => "Amber",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackSettings {
    #[serde(default = "default_true")]
    pub pause_on_noisy: bool,
    #[serde(default = "default_true")]
    pub handle_audio_focus: bool,
    #[serde(default = "default_true")]
    pub seamless_transition: bool,
    #[serde(default)]
    pub netease_quality: NeteaseQuality,
    #[serde(default)]
    pub lyrics_settings: LyricsDisplaySettings,
    #[serde(default)]
    pub theme_mode: ThemeMode,
    #[serde(default)]
    pub color_source: ThemeColorSource,
    /// Legacy setting retained for backward-compatible JSON deserialization.
    #[serde(default)]
    pub dynamic_artwork_color: bool,
    #[serde(default)]
    pub color_seed: Md3ColorSeed,
}

impl Default for PlaybackSettings {
    fn default() -> Self {
        Self {
            pause_on_noisy: true,
            handle_audio_focus: true,
            seamless_transition: true,
            netease_quality: NeteaseQuality::Exhigh,
            lyrics_settings: LyricsDisplaySettings::default(),
            theme_mode: ThemeMode::System,
            color_source: ThemeColorSource::Wallpaper,
            dynamic_artwork_color: false,
            color_seed: Md3ColorSeed::Indigo,
        }
    }
}

pub fn format_duration_ms(duration_ms: i64) -> String {
    if duration_ms <= 0 {
        return "00:00".to_string();
    }
    let total_sec = duration_ms / 1000;
    let hours = total_sec / 3600;
    let mins = (total_sec % 3600) / 60;
    let secs = total_sec % 60;
    if hours > 0 {
        format!("{hours}:{mins:02}:{secs:02}")
    } else {
        format!("{mins:02}:{secs:02}")
    }
}

// ===== Lyrics Models =====

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum LyricSourceType {
    NeteaseYrc,
    NeteaseLrc,
    LocalSidecar,
    LocalEmbedded,
    NeteaseMatched,
    QqMusic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricBinding {
    pub source: TrackSource,
    pub song_id: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum LyricBackgroundStyle {
    #[default]
    Ambient,
    Surface,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum LyricAlignment {
    #[default]
    Left,
    Center,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum LyricFontSize {
    Compact,
    #[default]
    Standard,
    Large,
}

impl LyricFontSize {
    pub fn main_pt(self) -> f32 {
        match self {
            Self::Compact => 20.0,
            Self::Standard => 24.0,
            Self::Large => 28.0,
        }
    }

    pub fn sub_pt(self) -> f32 {
        match self {
            Self::Compact => 13.0,
            Self::Standard => 15.0,
            Self::Large => 16.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum LyricSecondaryMode {
    None,
    #[default]
    Translation,
    Romaji,
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum LyricBottomControlStyle {
    #[default]
    Full,
    Compact,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricsDisplaySettings {
    #[serde(default)]
    pub background_style: LyricBackgroundStyle,
    #[serde(default)]
    pub alignment: LyricAlignment,
    #[serde(default)]
    pub font_size: LyricFontSize,
    #[serde(default)]
    pub secondary_mode: LyricSecondaryMode,
    #[serde(default)]
    pub bottom_control_style: LyricBottomControlStyle,
    #[serde(default = "default_true")]
    pub enable_word_karaoke: bool,
    #[serde(default = "default_true")]
    pub enable_depth_blur: bool,
    #[serde(default = "default_true")]
    pub show_cover_preview_lyric: bool,
}

impl Default for LyricsDisplaySettings {
    fn default() -> Self {
        Self {
            background_style: LyricBackgroundStyle::Ambient,
            alignment: LyricAlignment::Left,
            font_size: LyricFontSize::Standard,
            secondary_mode: LyricSecondaryMode::Translation,
            bottom_control_style: LyricBottomControlStyle::Full,
            enable_word_karaoke: true,
            enable_depth_blur: true,
            show_cover_preview_lyric: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricWord {
    pub start_ms: i64,
    pub duration_ms: i64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricLine {
    pub start_ms: i64,
    pub end_ms: i64,
    pub text: String,
    #[serde(default)]
    pub translation: Option<String>,
    #[serde(default)]
    pub romaji: Option<String>,
    #[serde(default)]
    pub words: Vec<LyricWord>,
    #[serde(default)]
    pub is_duet: bool,
    #[serde(default)]
    pub is_background: bool,
    #[serde(default)]
    pub background_line: Option<Box<LyricLine>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedLyrics {
    pub track_id: String,
    pub source_type: LyricSourceType,
    #[serde(default)]
    pub lines: Vec<LyricLine>,
    #[serde(default = "default_true")]
    pub is_synced: bool,
    #[serde(default)]
    pub is_pure_music: bool,
    #[serde(default)]
    pub has_word_timing: bool,
    #[serde(default)]
    pub has_translation: bool,
    #[serde(default)]
    pub has_romaji: bool,
    #[serde(default)]
    pub credits: Vec<String>,
    #[serde(default)]
    pub matched_song_id: Option<i64>,
    #[serde(default)]
    pub format_label: Option<String>,
}

impl ParsedLyrics {
    pub fn empty(
        track_id: impl Into<String>,
        source_type: LyricSourceType,
        format_label: Option<&str>,
    ) -> Self {
        Self {
            track_id: track_id.into(),
            source_type,
            lines: Vec::new(),
            is_synced: true,
            is_pure_music: false,
            has_word_timing: false,
            has_translation: false,
            has_romaji: false,
            credits: Vec::new(),
            matched_song_id: None,
            format_label: format_label.map(|s| s.to_string()),
        }
    }

    pub fn display_source_badge(&self) -> String {
        match self.source_type {
            LyricSourceType::NeteaseYrc | LyricSourceType::NeteaseLrc => "网易云".to_string(),
            LyricSourceType::NeteaseMatched => "在线匹配".to_string(),
            LyricSourceType::QqMusic => "QQ 音乐".to_string(),
            LyricSourceType::LocalSidecar => {
                let fmt = self
                    .format_label
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("LRC");
                format!("本地 {fmt}")
            }
            LyricSourceType::LocalEmbedded => {
                let fmt = self
                    .format_label
                    .as_deref()
                    .filter(|s| !s.trim().is_empty() && *s != "LRC");
                if let Some(fmt) = fmt {
                    format!("内嵌 {fmt}")
                } else {
                    "音频内嵌".to_string()
                }
            }
        }
    }

    pub fn to_copyable_text(
        &self,
        secondary_mode: LyricSecondaryMode,
        pure_music_title: &str,
    ) -> String {
        if self.is_pure_music {
            return pure_music_title.to_string();
        }
        let all_indices: Vec<usize> = (0..self.lines.len()).collect();
        self.to_copyable_text_for_indices(&all_indices, secondary_mode)
    }

    pub fn to_copyable_text_for_indices(
        &self,
        indices: &[usize],
        secondary_mode: LyricSecondaryMode,
    ) -> String {
        let show_roma = matches!(
            secondary_mode,
            LyricSecondaryMode::Romaji | LyricSecondaryMode::Both
        );
        let show_trans = matches!(
            secondary_mode,
            LyricSecondaryMode::Translation | LyricSecondaryMode::Both
        );
        let mut out = String::new();
        let mut first = true;
        for &idx in indices {
            let Some(line) = self.lines.get(idx) else {
                continue;
            };
            if !first {
                out.push('\n');
            }
            first = false;
            out.push_str(&line.text);
            if show_roma {
                if let Some(roma) = line.romaji.as_deref().filter(|s| !s.trim().is_empty()) {
                    out.push('\n');
                    out.push_str(roma);
                }
            }
            if show_trans {
                if let Some(tr) = line.translation.as_deref().filter(|s| !s.trim().is_empty()) {
                    out.push('\n');
                    out.push_str(tr);
                }
            }
            if let Some(bg) = line.background_line.as_deref() {
                if !bg.text.trim().is_empty() {
                    out.push('\n');
                    out.push_str(&bg.text);
                    if show_roma {
                        if let Some(roma) = bg.romaji.as_deref().filter(|s| !s.trim().is_empty()) {
                            out.push('\n');
                            out.push_str(roma);
                        }
                    }
                    if show_trans {
                        if let Some(tr) = bg.translation.as_deref().filter(|s| !s.trim().is_empty())
                        {
                            out.push('\n');
                            out.push_str(tr);
                        }
                    }
                }
            }
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum LyricsLoadState {
    #[default]
    Idle,
    Loading {
        track_id: String,
    },
    Ready(ParsedLyrics),
    Empty {
        track_id: String,
        reason: String,
    },
    Error {
        track_id: String,
        message: String,
    },
}

// ===== Stem Separation Models =====

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StemPreset {
    Original,
    Accompaniment,
    VocalsOnly,
    KaraokeGuide,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StemSeparationConfig {
    pub enabled: bool,
    pub vocal_gain: f32,
    pub accompaniment_gain: f32,
}

impl Default for StemSeparationConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            vocal_gain: 1.0,
            accompaniment_gain: 1.0,
        }
    }
}

impl StemSeparationConfig {
    fn is_close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.025
    }

    pub fn active_preset(self) -> StemPreset {
        if !self.enabled {
            return StemPreset::Original;
        }
        if Self::is_close(self.vocal_gain, 0.0) && Self::is_close(self.accompaniment_gain, 1.0) {
            StemPreset::Accompaniment
        } else if Self::is_close(self.vocal_gain, 1.0)
            && Self::is_close(self.accompaniment_gain, 0.0)
        {
            StemPreset::VocalsOnly
        } else if Self::is_close(self.vocal_gain, 0.22)
            && Self::is_close(self.accompaniment_gain, 1.0)
        {
            StemPreset::KaraokeGuide
        } else if Self::is_close(self.vocal_gain, 1.0)
            && Self::is_close(self.accompaniment_gain, 1.0)
        {
            StemPreset::Original
        } else {
            StemPreset::Custom
        }
    }

    /// Single-axis balance in `[-1.0, +1.0]`:
    /// - `-1.0`: pure vocals (`vocal_gain = 1.0, accompaniment_gain = 0.0`)
    /// - ` 0.0`: original balanced mix (`vocal_gain = 1.0, accompaniment_gain = 1.0`)
    /// - `+1.0`: pure accompaniment (`vocal_gain = 0.0, accompaniment_gain = 1.0`)
    pub fn balance(self) -> f32 {
        (self.accompaniment_gain - self.vocal_gain).clamp(-1.0, 1.0)
    }

    pub fn badge_label(self) -> &'static str {
        if !self.enabled {
            return "分轨";
        }
        let b = self.balance();
        if b <= -0.95 {
            "纯人声"
        } else if b < -0.04 {
            "人声"
        } else if b >= 0.95 {
            "纯伴奏"
        } else if b > 0.04 {
            "伴奏"
        } else {
            "原声"
        }
    }

    pub fn mix_sample(self, vocal: f32, accompaniment: f32) -> f32 {
        (vocal * self.vocal_gain + accompaniment * self.accompaniment_gain).clamp(-1.0, 1.0)
    }

    pub fn from_balance(balance: f32, enabled: bool) -> Self {
        let b = balance.clamp(-1.0, 1.0);
        if b < 0.0 {
            Self {
                enabled,
                vocal_gain: 1.0,
                accompaniment_gain: (1.0 + b).clamp(0.0, 1.0),
            }
        } else {
            Self {
                enabled,
                vocal_gain: (1.0 - b).clamp(0.0, 1.0),
                accompaniment_gain: 1.0,
            }
        }
    }

    pub fn from_preset(preset: StemPreset) -> Self {
        match preset {
            StemPreset::Original => Self {
                enabled: false,
                vocal_gain: 1.0,
                accompaniment_gain: 1.0,
            },
            StemPreset::Accompaniment => Self {
                enabled: true,
                vocal_gain: 0.0,
                accompaniment_gain: 1.0,
            },
            StemPreset::VocalsOnly => Self {
                enabled: true,
                vocal_gain: 1.0,
                accompaniment_gain: 0.0,
            },
            StemPreset::KaraokeGuide => Self {
                enabled: true,
                vocal_gain: 0.22,
                accompaniment_gain: 1.0,
            },
            StemPreset::Custom => Self {
                enabled: true,
                vocal_gain: 0.5,
                accompaniment_gain: 1.0,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StemEngineStatus {
    #[default]
    Idle,
    Buffering,
    Active,
    Unsupported,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenSourceComponent {
    Egui,
    IconPark,
    Resvg,
    Symphonia,
    OnnxRuntime,
    BeatThis,
    SKey,
    AndroidGameActivity,
}

impl OpenSourceComponent {
    pub const ALL: [Self; 8] = [
        Self::Egui,
        Self::IconPark,
        Self::Resvg,
        Self::Symphonia,
        Self::OnnxRuntime,
        Self::BeatThis,
        Self::SKey,
        Self::AndroidGameActivity,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Egui => "egui / eframe",
            Self::IconPark => "ByteDance IconPark",
            Self::Resvg => "resvg & tiny-skia",
            Self::Symphonia => "Symphonia",
            Self::OnnxRuntime => "ONNX Runtime & ort",
            Self::BeatThis => "Beat This! (CPJKU)",
            Self::SKey => "S-KEY (Deezer)",
            Self::AndroidGameActivity => "AndroidX GameActivity & android-activity",
        }
    }

    pub fn license_name(self) -> &'static str {
        match self {
            Self::Egui => "MIT / Apache License 2.0",
            Self::IconPark => "Apache License 2.0",
            Self::Resvg => "MPL-2.0 / BSD-3-Clause",
            Self::Symphonia => "Mozilla Public License 2.0",
            Self::OnnxRuntime => "MIT License",
            Self::BeatThis => "MIT License",
            Self::SKey => "MIT License",
            Self::AndroidGameActivity => "Apache License 2.0",
        }
    }

    pub fn license_text(self) -> &'static str {
        match self {
            Self::Egui => {
                "egui / eframe is dual-licensed under the MIT License and Apache License, Version 2.0.\n\nPermission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files, to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software."
            }
            Self::IconPark => {
                "IconPark — Copyright (c) ByteDance.\n\nLicensed under the Apache License, Version 2.0 (the \"License\"); you may not use these icons except in compliance with the License.\n\nhttps://github.com/bytedance/IconPark"
            }
            Self::Resvg => {
                "resvg is licensed under the Mozilla Public License, Version 2.0 (MPL-2.0); tiny-skia is licensed under the BSD 3-Clause License.\n\nhttps://github.com/linebender/resvg"
            }
            Self::Symphonia => {
                "Symphonia is licensed under the Mozilla Public License, Version 2.0 (MPL-2.0).\n\nhttps://www.mozilla.org/en-US/MPL/2.0/"
            }
            Self::OnnxRuntime => {
                "MIT License\n\nCopyright (c) Microsoft Corporation.\n\nPermission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the \"Software\"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:\n\nThe above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software."
            }
            Self::BeatThis => {
                "Beat This! — Copyright (c) 2024 Institute of Computational Perception, JKU Linz, Austria.\n\nLicensed under the MIT License.\n\nhttps://github.com/CPJKU/beat_this"
            }
            Self::SKey => {
                "S-KEY — Copyright (c) 2019-present, Deezer SA.\n\nLicensed under the MIT License.\n\nhttps://github.com/deezer/skey"
            }
            Self::AndroidGameActivity => {
                "Licensed under the Apache License, Version 2.0 (the \"License\"); you may not use this file except in compliance with the License.\n\nhttp://www.apache.org/licenses/LICENSE-2.0"
            }
        }
    }
}

/// Binary search matching `LyricsStage.kt`'s `findActiveLineIndex`.
pub fn find_active_line_index(lines: &[LyricLine], position_ms: i64) -> isize {
    if lines.is_empty() || position_ms < lines[0].start_ms {
        return -1;
    }
    let mut low = 0usize;
    let mut high = lines.len() - 1;
    let mut ans = 0usize;
    while low <= high {
        let mid = low + (high - low) / 2;
        if lines[mid].start_ms <= position_ms {
            ans = mid;
            low = mid + 1;
        } else if mid == 0 {
            break;
        } else {
            high = mid - 1;
        }
    }
    ans as isize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_produce_expected_vocal_and_accompaniment_mixes() {
        let acc = StemSeparationConfig::from_preset(StemPreset::Accompaniment);
        assert!(acc.enabled);
        assert_eq!(acc.active_preset(), StemPreset::Accompaniment);
        assert_eq!(acc.badge_label(), "纯伴奏");
        assert!((acc.mix_sample(0.6, 0.4) - 0.4).abs() < 0.001);

        let vocal_only = StemSeparationConfig::from_preset(StemPreset::VocalsOnly);
        assert!(vocal_only.enabled);
        assert_eq!(vocal_only.active_preset(), StemPreset::VocalsOnly);
        assert_eq!(vocal_only.badge_label(), "纯人声");
        assert!((vocal_only.mix_sample(0.6, 0.4) - 0.6).abs() < 0.001);

        let karaoke = StemSeparationConfig::from_preset(StemPreset::KaraokeGuide);
        assert!(karaoke.enabled);
        assert_eq!(karaoke.active_preset(), StemPreset::KaraokeGuide);
        assert_eq!(karaoke.badge_label(), "伴奏");
        assert!((karaoke.mix_sample(0.5, 0.4) - (0.22 * 0.5 + 0.4)).abs() < 0.001);

        let orig = StemSeparationConfig::from_preset(StemPreset::Original);
        assert!(!orig.enabled);
        assert_eq!(orig.active_preset(), StemPreset::Original);
        assert_eq!(orig.badge_label(), "分轨");

        let center = StemSeparationConfig::from_balance(0.0, true);
        assert!((center.vocal_gain - 1.0).abs() < 0.001);
        assert!((center.accompaniment_gain - 1.0).abs() < 0.001);
        assert!((center.balance() - 0.0).abs() < 0.001);
        assert_eq!(center.badge_label(), "原声");

        let left_voc = StemSeparationConfig::from_balance(-1.0, true);
        assert!((left_voc.vocal_gain - 1.0).abs() < 0.001);
        assert!((left_voc.accompaniment_gain - 0.0).abs() < 0.001);
        assert!((left_voc.balance() - (-1.0)).abs() < 0.001);
        assert_eq!(left_voc.badge_label(), "纯人声");

        let left_half = StemSeparationConfig::from_balance(-0.5, true);
        assert!((left_half.vocal_gain - 1.0).abs() < 0.001);
        assert!((left_half.accompaniment_gain - 0.5).abs() < 0.001);
        assert!((left_half.balance() - (-0.5)).abs() < 0.001);
        assert_eq!(left_half.badge_label(), "人声");

        let right_acc = StemSeparationConfig::from_balance(1.0, true);
        assert!((right_acc.vocal_gain - 0.0).abs() < 0.001);
        assert!((right_acc.accompaniment_gain - 1.0).abs() < 0.001);
        assert!((right_acc.balance() - 1.0).abs() < 0.001);
        assert_eq!(right_acc.badge_label(), "纯伴奏");
    }

    #[test]
    fn find_active_line_index_binary_search_matches_boundaries() {
        let mk = |s, e, t: &str| LyricLine {
            start_ms: s,
            end_ms: e,
            text: t.to_string(),
            translation: None,
            romaji: None,
            words: Vec::new(),
            is_duet: false,
            is_background: false,
            background_line: None,
        };
        let lines = vec![
            mk(4000, 8000, "A"),
            mk(8000, 12000, "B"),
            mk(15000, 20000, "C"),
        ];
        assert_eq!(find_active_line_index(&lines, 0), -1);
        assert_eq!(find_active_line_index(&lines, 3999), -1);
        assert_eq!(find_active_line_index(&lines, 4000), 0);
        assert_eq!(find_active_line_index(&lines, 7999), 0);
        assert_eq!(find_active_line_index(&lines, 8000), 1);
        assert_eq!(find_active_line_index(&lines, 14999), 1);
        assert_eq!(find_active_line_index(&lines, 15000), 2);
        assert_eq!(find_active_line_index(&lines, 99999), 2);
    }
}
