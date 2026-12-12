use crate::model::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AppLanguageOption {
    #[default]
    System,
    English,
    Chinese,
}

impl AppLanguageOption {
    pub const ALL: [Self; 3] = [Self::System, Self::English, Self::Chinese];

    pub fn resolve(self, system_locale: &str) -> Lang {
        match self {
            Self::Chinese => Lang::Zh,
            Self::English => Lang::En,
            Self::System => {
                if system_locale.to_ascii_lowercase().starts_with("zh") {
                    Lang::Zh
                } else {
                    Lang::En
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Lang {
    #[default]
    Zh,
    En,
}

impl Lang {
    pub fn pick<'a>(self, zh: &'a str, en: &'a str) -> &'a str {
        match self {
            Self::Zh => zh,
            Self::En => en,
        }
    }

    pub fn format_track_count(self, count: usize) -> String {
        match self {
            Self::Zh => format!("{count} 首"),
            Self::En => {
                if count == 1 {
                    "1 track".to_string()
                } else {
                    format!("{count} tracks")
                }
            }
        }
    }

    pub fn unknown_artist(self) -> &'static str {
        self.pick("未知歌手", "Unknown Artist")
    }

    pub fn unknown_album(self) -> &'static str {
        self.pick("未知专辑", "Unknown Album")
    }

    pub fn unknown_song(self) -> &'static str {
        self.pick("未知歌曲", "Unknown Track")
    }

    pub fn localized_artist<'a>(self, artist: &'a str) -> &'a str {
        if is_unknown_artist_name(artist) {
            self.unknown_artist()
        } else {
            artist
        }
    }

    pub fn localized_album<'a>(self, album: &'a str) -> &'a str {
        if is_unknown_album_name(album) {
            self.unknown_album()
        } else {
            album
        }
    }

    pub fn localized_format_badge<'a>(self, badge: &'a str) -> &'a str {
        match badge {
            "" | "音频" | "Audio" => self.pick("音频", "Audio"),
            "在线" | "Online" => self.pick("在线", "Online"),
            other => other,
        }
    }

    pub fn track_source_label(self, source: TrackSource) -> &'static str {
        match source {
            TrackSource::Local => self.pick("本地", "Local"),
            TrackSource::Online => self.pick("在线", "Online"),
            TrackSource::Netease => self.pick("网易云", "NetEase"),
            TrackSource::QqMusic => self.pick("QQ 音乐", "QQ Music"),
        }
    }

    pub fn quality_label(self, q: NeteaseQuality) -> &'static str {
        match q {
            NeteaseQuality::Standard => self.pick("标准 (128k)", "Standard (128k)"),
            NeteaseQuality::Exhigh => self.pick("极高 (320k)", "High (320k)"),
            NeteaseQuality::Lossless => self.pick("无损 SQ", "Lossless SQ"),
            NeteaseQuality::Hires => "Hi-Res",
        }
    }

    pub fn play_mode_label(self, mode: PlayMode) -> &'static str {
        match mode {
            PlayMode::Order => self.pick("列表循环", "Repeat All"),
            PlayMode::Shuffle => self.pick("随机播放", "Shuffle"),
            PlayMode::Single => self.pick("单曲循环", "Repeat One"),
        }
    }

    pub fn sort_order_label(self, order: TrackSortOrder) -> &'static str {
        match order {
            TrackSortOrder::Default => self.pick("默认", "Default"),
            TrackSortOrder::Title => self.pick("按标题", "Title"),
            TrackSortOrder::Artist => self.pick("按歌手", "Artist"),
            TrackSortOrder::Duration => self.pick("按时长", "Duration"),
        }
    }

    pub fn sleep_timer_label(self, opt: SleepTimerOption) -> &'static str {
        match opt {
            SleepTimerOption::Off => self.pick("关闭", "Off"),
            SleepTimerOption::Min15 => self.pick("15 分钟", "15 min"),
            SleepTimerOption::Min30 => self.pick("30 分钟", "30 min"),
            SleepTimerOption::Min45 => self.pick("45 分钟", "45 min"),
            SleepTimerOption::Min60 => self.pick("60 分钟", "60 min"),
            SleepTimerOption::AfterTrack => self.pick("播完当前曲目", "After current track"),
        }
    }

    pub fn online_kind_label(self, kind: OnlineSourceKind) -> &'static str {
        match kind {
            OnlineSourceKind::DirectAudio => self.pick("直链音频", "Direct Audio"),
            OnlineSourceKind::PlaylistM3u => self.pick("M3U 歌单", "M3U Playlist"),
            OnlineSourceKind::JsonFeed => self.pick("JSON 曲单", "JSON Feed"),
        }
    }

    pub fn language_option_label(self, opt: AppLanguageOption) -> &'static str {
        match opt {
            AppLanguageOption::System => self.pick("跟随系统", "Follow System"),
            AppLanguageOption::English => "English",
            AppLanguageOption::Chinese => "简体中文",
        }
    }

    pub fn stem_badge_label(self, cfg: StemSeparationConfig) -> &'static str {
        if !cfg.enabled {
            return self.pick("分轨", "Stems");
        }
        let b = cfg.balance();
        if b <= -0.95 {
            self.pick("纯人声", "Vocals Only")
        } else if b < -0.04 {
            self.pick("人声", "Vocals")
        } else if b >= 0.95 {
            self.pick("纯伴奏", "Instrumental")
        } else if b > 0.04 {
            self.pick("伴奏", "Accomp.")
        } else {
            self.pick("原声", "Original")
        }
    }

    pub fn stem_center_label(self, cfg: StemSeparationConfig) -> String {
        let b = cfg.balance();
        if !cfg.enabled || b.abs() < 0.04 {
            self.pick("原声", "Original").to_string()
        } else if b <= -0.96 {
            self.pick("纯人声", "Vocals Only").to_string()
        } else if b < 0.0 {
            let pct = (-b * 100.0).round() as i32;
            match self {
                Self::Zh => format!("人声 {pct}%"),
                Self::En => format!("Vocals {pct}%"),
            }
        } else if b >= 0.96 {
            self.pick("纯伴奏", "Instrumental").to_string()
        } else {
            let pct = (b * 100.0).round() as i32;
            match self {
                Self::Zh => format!("伴奏 {pct}%"),
                Self::En => format!("Accomp. {pct}%"),
            }
        }
    }

    pub fn stem_status_summary(self, enabled: bool, status: StemEngineStatus) -> &'static str {
        let eff = if enabled {
            status
        } else {
            StemEngineStatus::Idle
        };
        match eff {
            StemEngineStatus::Buffering => {
                self.pick("正在准备 Breeze 分轨…", "Preparing Breeze separation…")
            }
            StemEngineStatus::Unsupported => self.pick(
                "Breeze 不支持此音频格式，正在播放原声。",
                "Breeze does not support this audio format. Playing the original mix.",
            ),
            StemEngineStatus::Failed => self.pick(
                "Breeze 分轨失败，正在播放原声。",
                "Breeze separation failed. Playing the original mix.",
            ),
            StemEngineStatus::Idle | StemEngineStatus::Active => {
                self.pick("Breeze · 端侧实时分轨", "Breeze · On-device separation")
            }
        }
    }

    pub fn lyric_source_badge(self, lyrics: &ParsedLyrics) -> String {
        match lyrics.source_type {
            LyricSourceType::NeteaseYrc | LyricSourceType::NeteaseLrc => {
                self.pick("网易云", "NetEase").to_string()
            }
            LyricSourceType::NeteaseMatched => self.pick("在线匹配", "Matched").to_string(),
            LyricSourceType::QqMusic => self.pick("QQ 音乐", "QQ Music").to_string(),
            LyricSourceType::LocalSidecar => {
                let fmt = lyrics
                    .format_label
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("LRC");
                match self {
                    Self::Zh => format!("本地 {fmt}"),
                    Self::En => format!("Local {fmt}"),
                }
            }
            LyricSourceType::LocalEmbedded => {
                let fmt = lyrics
                    .format_label
                    .as_deref()
                    .filter(|s| !s.trim().is_empty() && *s != "LRC");
                match (self, fmt) {
                    (Self::Zh, Some(f)) => format!("内嵌 {f}"),
                    (Self::En, Some(f)) => format!("Embedded {f}"),
                    (Self::Zh, None) => "音频内嵌".to_string(),
                    (Self::En, None) => "Embedded".to_string(),
                }
            }
        }
    }

    pub fn lyric_secondary_short(self, mode: LyricSecondaryMode) -> &'static str {
        match mode {
            LyricSecondaryMode::None => self.pick("原", "Orig"),
            LyricSecondaryMode::Translation => self.pick("译", "Tr"),
            LyricSecondaryMode::Romaji => self.pick("音", "Rom"),
            LyricSecondaryMode::Both => self.pick("全", "All"),
        }
    }

    pub fn lyric_secondary_label(self, mode: LyricSecondaryMode) -> &'static str {
        match mode {
            LyricSecondaryMode::None => self.pick("仅原文", "Original"),
            LyricSecondaryMode::Translation => self.pick("双语", "Bilingual"),
            LyricSecondaryMode::Romaji => self.pick("罗马音", "Romaji"),
            LyricSecondaryMode::Both => self.pick("译+音", "Tr + Rom"),
        }
    }

    pub fn lyric_bg_label(self, style: LyricBackgroundStyle) -> &'static str {
        match style {
            LyricBackgroundStyle::Ambient => self.pick("封面流光", "Ambient Glow"),
            LyricBackgroundStyle::Surface => self.pick("纯净界面", "Clean Surface"),
        }
    }

    pub fn lyric_align_label(self, align: LyricAlignment) -> &'static str {
        match align {
            LyricAlignment::Left => self.pick("左对齐", "Left"),
            LyricAlignment::Center => self.pick("居中", "Center"),
        }
    }

    pub fn lyric_font_size_label(self, size: LyricFontSize) -> &'static str {
        match size {
            LyricFontSize::Compact => self.pick("紧凑", "Compact"),
            LyricFontSize::Standard => self.pick("标准", "Standard"),
            LyricFontSize::Large => self.pick("大号", "Large"),
        }
    }

    pub fn lyric_bottom_style_label(self, style: LyricBottomControlStyle) -> &'static str {
        match style {
            LyricBottomControlStyle::Full => self.pick("完整播控", "Full Controls"),
            LyricBottomControlStyle::Compact => self.pick("极简紧凑", "Compact"),
        }
    }

    pub fn qq_app_name(self, method: QqMusicLoginMethod) -> &'static str {
        match method {
            QqMusicLoginMethod::Qq => "QQ",
            QqMusicLoginMethod::Wechat => self.pick("微信", "WeChat"),
        }
    }

    pub fn qq_tab_label(self, method: QqMusicLoginMethod) -> &'static str {
        match method {
            QqMusicLoginMethod::Qq => self.pick("QQ 扫码", "QQ QR code"),
            QqMusicLoginMethod::Wechat => self.pick("微信扫码", "WeChat QR code"),
        }
    }
}

pub fn is_unknown_artist_name(artist: &str) -> bool {
    let trimmed = artist.trim();
    trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("<unknown>")
        || trimmed == "未知歌手"
        || trimmed.eq_ignore_ascii_case("Unknown Artist")
}

pub fn is_unknown_album_name(album: &str) -> bool {
    let trimmed = album.trim();
    trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("<unknown>")
        || trimmed == "未知专辑"
        || trimmed.eq_ignore_ascii_case("Unknown Album")
}
