use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;

use crate::lyrics::classifier::{
    SecondaryKind, classify_secondary_track, normalize_secondary_tracks,
};
use crate::lyrics::word_formats;
use crate::model::{LyricLine, LyricSourceType, LyricWord, ParsedLyrics, QqMusicLyric};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NeteaseLyricRawResult {
    pub song_id: i64,
    pub lrc: String,
    pub tlyric: String,
    pub romalrc: String,
    pub yrc: String,
    pub ytlrc: String,
    pub yromalrc: String,
    pub is_pure_music: bool,
}

impl NeteaseLyricRawResult {
    pub fn has_any_lyric(&self) -> bool {
        !self.yrc.trim().is_empty() || !self.lrc.trim().is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LyricFormatHint {
    Auto,
    Lrc,
    Eslrc,
    Yrc,
    Ttml,
    Qrc,
    Krc,
    Lys,
}

impl LyricFormatHint {
    pub fn label(self) -> Option<&'static str> {
        match self {
            Self::Auto => None,
            Self::Lrc => Some("LRC"),
            Self::Eslrc => Some("ESLRC"),
            Self::Yrc => Some("YRC"),
            Self::Ttml => Some("TTML"),
            Self::Qrc => Some("QRC"),
            Self::Krc => Some("KRC"),
            Self::Lys => Some("LYS"),
        }
    }

    pub fn from_extension(ext: Option<&str>) -> Self {
        let Some(raw) = ext else { return Self::Auto };
        match raw
            .trim()
            .trim_start_matches('.')
            .to_ascii_lowercase()
            .as_str()
        {
            "yrc" => Self::Yrc,
            "ttml" | "xml" => Self::Ttml,
            "qrc" => Self::Qrc,
            "krc" => Self::Krc,
            "lys" => Self::Lys,
            "eslrc" | "elrc" => Self::Eslrc,
            "lrc" => Self::Lrc,
            _ => Self::Auto,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct RawTimedEntry {
    pub start_ms: i64,
    pub text: String,
    pub words: Vec<LyricWord>,
    pub explicit_end_ms: Option<i64>,
}

fn re_lrc_tag() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"\[(\d{1,3}):(\d{1,2})(?:[.:](\d{1,3}))?\]").unwrap())
}

fn re_enhanced_word() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"<(\d{1,3}):(\d{1,2})(?:[.:](\d{1,3}))?>").unwrap())
}

fn re_offset() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"(?i)\[offset:\s*([+-]?\d+)\s*\]").unwrap())
}

fn re_meta_tag() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(
            r"(?i)^\[(ti|ar|al|by|re|ve|length|total|id|hash|sign|qq|offset|language|type):.*\]$",
        )
        .unwrap()
    })
}

fn re_yrc_line() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"^\[(-?\d+),(-?\d+)\](.*)$").unwrap())
}

fn re_yrc_word() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"\((\d+),(\d+)(?:,-?\d+)?\)").unwrap())
}

fn re_json_tx() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r#""tx"\s*:\s*"((?:\\.|[^"\\])*)""#).unwrap())
}

fn re_detect_krc() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"(?m)^\[-?\d+,-?\d+\]\s*<-?\d+,-?\d+(?:,-?\d+)?>").unwrap())
}

fn re_detect_yrc() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"(?m)^\[-?\d+,-?\d+\]\s*\(\d+,\d+(?:,-?\d+)?\)").unwrap())
}

fn re_detect_qrc() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(r"(?m)^\[-?\d+,-?\d+\][^(\r\n]+\(-?\d+,-?\d+(?:,-?\d+)?\)").unwrap()
    })
}

fn re_detect_lys() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"(?m)^\[\d+\][^\r\n]*\(-?\d+,-?\d+(?:,-?\d+)?\)").unwrap())
}

const PURE_MUSIC_HINTS: [&str; 5] = [
    "纯音乐，请欣赏",
    "纯音乐,请欣赏",
    "纯音乐，请尽情欣赏",
    "纯音乐，敬请欣赏",
    "pure music",
];

const CREDIT_LINE_PREFIXES: [&str; 19] = [
    "作词",
    "作曲",
    "编曲",
    "制作人",
    "混音",
    "母带",
    "录音",
    "监制",
    "出品",
    "和声",
    "吉他",
    "贝斯",
    "鼓",
    "弦乐",
    "钢琴",
    "词：",
    "曲：",
    "词:",
    "曲:",
];

pub fn decode_smart_charset(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    if bytes.len() >= 3 && bytes[0] == 0xEF && bytes[1] == 0xBB && bytes[2] == 0xBF {
        return String::from_utf8_lossy(&bytes[3..]).into_owned();
    }
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let (s, _, _) = encoding_rs::UTF_16LE.decode(&bytes[2..]);
        return s.into_owned();
    }
    if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
        let (s, _, _) = encoding_rs::UTF_16BE.decode(&bytes[2..]);
        return s.into_owned();
    }
    if let Ok(utf8) = std::str::from_utf8(bytes) {
        return utf8.to_string();
    }
    let (decoded, _, _) = encoding_rs::GB18030.decode(bytes);
    decoded.into_owned()
}

pub fn parse_netease(
    track_id: &str,
    raw: &NeteaseLyricRawResult,
    is_matched: bool,
) -> ParsedLyrics {
    parse_netease_with_source(
        track_id,
        raw,
        if is_matched {
            LyricSourceType::NeteaseMatched
        } else {
            LyricSourceType::NeteaseYrc
        },
        if is_matched {
            LyricSourceType::NeteaseMatched
        } else {
            LyricSourceType::NeteaseLrc
        },
    )
}

pub fn parse_qq_music(track_id: &str, song_id: i64, lyric: &QqMusicLyric) -> ParsedLyrics {
    let source = LyricSourceType::QqMusic;
    let qrc = word_formats::parse_qrc(track_id, &lyric.text, source);
    if !qrc.lines.is_empty() {
        let trans = parse_timed_lrc_entries(&lyric.translation).0;
        let roma = parse_timed_lrc_entries(&lyric.romaji).0;
        let mut merged = merge_secondary_timelines(qrc.lines, &trans, &roma, 450);
        normalize_secondary_tracks(&mut merged);
        let has_translation = merged.iter().any(|l| {
            l.translation
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
        });
        let has_romaji = merged
            .iter()
            .any(|l| l.romaji.as_deref().is_some_and(|s| !s.trim().is_empty()));
        return ParsedLyrics {
            lines: merged,
            matched_song_id: Some(song_id),
            has_translation,
            has_romaji,
            ..qrc
        };
    }
    parse_lrc_bundle(
        track_id,
        &lyric.text,
        &lyric.translation,
        &lyric.romaji,
        source,
        Some(song_id),
        "LRC",
    )
}

fn parse_netease_with_source(
    track_id: &str,
    raw: &NeteaseLyricRawResult,
    yrc_source_type: LyricSourceType,
    lrc_source_type: LyricSourceType,
) -> ParsedLyrics {
    let matched_id = if raw.song_id > 0 {
        Some(raw.song_id)
    } else {
        None
    };
    if raw.is_pure_music {
        let mut p = ParsedLyrics::empty(
            track_id,
            lrc_source_type,
            Some(if !raw.yrc.trim().is_empty() {
                "YRC"
            } else {
                "LRC"
            }),
        );
        p.is_pure_music = true;
        p.matched_song_id = matched_id;
        return p;
    }
    if !raw.yrc.trim().is_empty() {
        let trans = if raw.ytlrc.trim().is_empty() {
            raw.tlyric.as_str()
        } else {
            raw.ytlrc.as_str()
        };
        let roma = if raw.yromalrc.trim().is_empty() {
            raw.romalrc.as_str()
        } else {
            raw.yromalrc.as_str()
        };
        let yrc_parsed = parse_yrc(track_id, &raw.yrc, trans, roma, yrc_source_type, matched_id);
        if !yrc_parsed.lines.is_empty() || yrc_parsed.is_pure_music {
            return yrc_parsed;
        }
    }
    parse_lrc_bundle(
        track_id,
        &raw.lrc,
        &raw.tlyric,
        &raw.romalrc,
        lrc_source_type,
        matched_id,
        "LRC",
    )
}

pub fn parse_local_lyrics_bytes(
    track_id: &str,
    bytes: &[u8],
    file_extension: Option<&str>,
    source_type: LyricSourceType,
) -> ParsedLyrics {
    if bytes.is_empty() {
        return ParsedLyrics::empty(track_id, source_type, None);
    }
    let hint = LyricFormatHint::from_extension(file_extension);

    if word_formats::is_krc_binary(bytes) {
        if let Some(decoded) = word_formats::decode_krc_bytes(bytes) {
            if !decoded.trim().is_empty() {
                return word_formats::parse_krc(track_id, &decoded, source_type);
            }
        }
    }

    if hint == LyricFormatHint::Qrc {
        if let Some(inflated) = word_formats::try_inflate_zlib_bytes(bytes) {
            if !inflated.trim().is_empty() {
                return parse_local_lyrics(track_id, &inflated, LyricFormatHint::Qrc, source_type);
            }
        }
    }

    parse_local_lyrics(track_id, &decode_smart_charset(bytes), hint, source_type)
}

pub fn parse_local_lyrics(
    track_id: &str,
    raw_text: &str,
    format_hint: LyricFormatHint,
    source_type: LyricSourceType,
) -> ParsedLyrics {
    let cleaned = raw_text.trim_start_matches('\u{FEFF}');
    if cleaned.trim().is_empty() {
        return ParsedLyrics::empty(track_id, source_type, format_hint.label());
    }

    if let Some(exported) = try_parse_netease_json_export(track_id, cleaned, source_type) {
        return exported;
    }

    let detected = detect_format(cleaned);
    let primary_format = match format_hint {
        LyricFormatHint::Auto => detected,
        LyricFormatHint::Lrc if detected != LyricFormatHint::Lrc => detected,
        other => other,
    };

    let primary = parse_with_format(track_id, cleaned, primary_format, source_type);
    if !primary.lines.is_empty() || primary.is_pure_music {
        return primary;
    }

    if detected != primary_format {
        let fallback = parse_with_format(track_id, cleaned, detected, source_type);
        if !fallback.lines.is_empty() || fallback.is_pure_music {
            return fallback;
        }
    }
    if primary_format != LyricFormatHint::Lrc && detected != LyricFormatHint::Lrc {
        return parse_with_format(track_id, cleaned, LyricFormatHint::Lrc, source_type);
    }
    primary
}

pub fn parse_local_lrc(
    track_id: &str,
    raw_text: &str,
    source_type: LyricSourceType,
) -> ParsedLyrics {
    parse_local_lyrics(track_id, raw_text, LyricFormatHint::Lrc, source_type)
}

pub fn parse_local_lrc_bytes(
    track_id: &str,
    bytes: &[u8],
    source_type: LyricSourceType,
) -> ParsedLyrics {
    parse_local_lyrics_bytes(track_id, bytes, Some("lrc"), source_type)
}

pub fn merge_external_secondary_tracks(
    base: ParsedLyrics,
    trans_text: &str,
    roma_text: &str,
    tolerance_ms: i64,
) -> ParsedLyrics {
    if base.lines.is_empty() || (trans_text.trim().is_empty() && roma_text.trim().is_empty()) {
        return base;
    }
    let trans_entries = parse_timed_lrc_entries(trans_text).0;
    let roma_entries = parse_timed_lrc_entries(roma_text).0;
    if trans_entries.is_empty() && roma_entries.is_empty() {
        return base;
    }
    let mut merged =
        merge_secondary_timelines(base.lines, &trans_entries, &roma_entries, tolerance_ms);
    normalize_secondary_tracks(&mut merged);
    let has_translation = merged.iter().any(|l| {
        l.translation
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
            || l.background_line
                .as_ref()
                .and_then(|bg| bg.translation.as_deref())
                .is_some_and(|s| !s.trim().is_empty())
    });
    let has_romaji = merged.iter().any(|l| {
        l.romaji.as_deref().is_some_and(|s| !s.trim().is_empty())
            || l.background_line
                .as_ref()
                .and_then(|bg| bg.romaji.as_deref())
                .is_some_and(|s| !s.trim().is_empty())
    });
    ParsedLyrics {
        lines: merged,
        has_translation,
        has_romaji,
        ..base
    }
}

pub fn merge_external_secondary_lines(
    base: ParsedLyrics,
    companion: &ParsedLyrics,
    tolerance_ms: i64,
) -> ParsedLyrics {
    if base.lines.is_empty() || companion.lines.is_empty() {
        return base;
    }
    let trans_entries: Vec<RawTimedEntry> = if !base.has_translation && companion.has_translation {
        companion
            .lines
            .iter()
            .filter_map(|l| {
                l.translation
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(|t| RawTimedEntry {
                        start_ms: l.start_ms,
                        text: t.to_string(),
                        words: Vec::new(),
                        explicit_end_ms: None,
                    })
            })
            .collect()
    } else {
        Vec::new()
    };
    let roma_entries: Vec<RawTimedEntry> = if !base.has_romaji && companion.has_romaji {
        companion
            .lines
            .iter()
            .filter_map(|l| {
                l.romaji
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(|r| RawTimedEntry {
                        start_ms: l.start_ms,
                        text: r.to_string(),
                        words: Vec::new(),
                        explicit_end_ms: None,
                    })
            })
            .collect()
    } else {
        Vec::new()
    };
    if trans_entries.is_empty() && roma_entries.is_empty() {
        return base;
    }
    let mut merged =
        merge_secondary_timelines(base.lines, &trans_entries, &roma_entries, tolerance_ms);
    normalize_secondary_tracks(&mut merged);
    let has_translation = merged.iter().any(|l| {
        l.translation
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
            || l.background_line
                .as_ref()
                .and_then(|bg| bg.translation.as_deref())
                .is_some_and(|s| !s.trim().is_empty())
    });
    let has_romaji = merged.iter().any(|l| {
        l.romaji.as_deref().is_some_and(|s| !s.trim().is_empty())
            || l.background_line
                .as_ref()
                .and_then(|bg| bg.romaji.as_deref())
                .is_some_and(|s| !s.trim().is_empty())
    });
    ParsedLyrics {
        lines: merged,
        has_translation,
        has_romaji,
        ..base
    }
}

fn parse_with_format(
    track_id: &str,
    text: &str,
    format: LyricFormatHint,
    source_type: LyricSourceType,
) -> ParsedLyrics {
    match format {
        LyricFormatHint::Ttml => word_formats::parse_ttml(track_id, text, source_type),
        LyricFormatHint::Krc => word_formats::parse_krc(track_id, text, source_type),
        LyricFormatHint::Qrc => word_formats::parse_qrc(track_id, text, source_type),
        LyricFormatHint::Lys => word_formats::parse_lys(track_id, text, source_type),
        LyricFormatHint::Yrc => parse_yrc(track_id, text, "", "", source_type, None),
        LyricFormatHint::Eslrc => {
            parse_lrc_bundle(track_id, text, "", "", source_type, None, "ESLRC")
        }
        LyricFormatHint::Lrc | LyricFormatHint::Auto => {
            parse_lrc_bundle(track_id, text, "", "", source_type, None, "LRC")
        }
    }
}

fn detect_format(text: &str) -> LyricFormatHint {
    let trimmed = text.trim_start();
    let head_end = trimmed
        .char_indices()
        .nth(4096)
        .map(|(idx, _)| idx)
        .unwrap_or(trimmed.len());
    let head_lower = trimmed[..head_end].to_ascii_lowercase();
    let full_lower = trimmed.to_ascii_lowercase();

    if (head_lower.contains("<tt") || full_lower.contains("</tt>")) && full_lower.contains("<p") {
        return LyricFormatHint::Ttml;
    }
    if head_lower.contains("<qrcinfos") || head_lower.contains("lyriccontent=") {
        return LyricFormatHint::Qrc;
    }
    if re_detect_krc().is_match(text) {
        return LyricFormatHint::Krc;
    }
    if re_detect_yrc().is_match(text) {
        return LyricFormatHint::Yrc;
    }
    if re_detect_qrc().is_match(text) {
        return LyricFormatHint::Qrc;
    }
    if re_detect_lys().is_match(text) {
        return LyricFormatHint::Lys;
    }
    LyricFormatHint::Lrc
}

fn try_parse_netease_json_export(
    track_id: &str,
    raw_text: &str,
    source_type: LyricSourceType,
) -> Option<ParsedLyrics> {
    let trimmed = raw_text.trim();
    if !trimmed.starts_with('{') || !trimmed.ends_with('}') {
        return None;
    }
    if !trimmed.contains("\"yrc\"") && !trimmed.contains("\"lrc\"") {
        return None;
    }
    let root = serde_json::from_str::<serde_json::Value>(trimmed).ok()?;
    let obj = root.as_object()?;
    let extract_field = |key: &str| -> String {
        match obj.get(key) {
            Some(serde_json::Value::String(s)) => s.clone(),
            Some(serde_json::Value::Object(m)) => m
                .get("lyric")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            _ => String::new(),
        }
    };
    let yrc = extract_field("yrc");
    let lrc = extract_field("lrc");
    let pure_music = obj
        .get("pureMusic")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
        || obj
            .get("nolyric")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
    if yrc.trim().is_empty() && lrc.trim().is_empty() && !pure_music {
        return None;
    }
    let raw = NeteaseLyricRawResult {
        song_id: obj.get("songId").and_then(|v| v.as_i64()).unwrap_or(0),
        lrc,
        tlyric: extract_field("tlyric"),
        romalrc: extract_field("romalrc"),
        yrc,
        ytlrc: extract_field("ytlrc"),
        yromalrc: extract_field("yromalrc"),
        is_pure_music: pure_music,
    };
    Some(parse_netease_with_source(
        track_id,
        &raw,
        source_type,
        source_type,
    ))
}

fn parse_yrc(
    track_id: &str,
    yrc_text: &str,
    trans_text: &str,
    roma_text: &str,
    source_type: LyricSourceType,
    matched_song_id: Option<i64>,
) -> ParsedLyrics {
    let global_offset_ms = extract_offset_ms(yrc_text);
    let mut credits = Vec::new();
    let mut raw_lines = Vec::new();
    let mut inline_extra_lrc = String::new();

    for raw_line in yrc_text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('{') && trimmed.ends_with('}') {
            if let Some(c) = extract_json_credit(trimmed) {
                credits.push(c);
            }
            continue;
        }
        let Some(cap) = re_yrc_line().captures(trimmed) else {
            if looks_like_lrc_timed_line(trimmed) {
                inline_extra_lrc.push_str(trimmed);
                inline_extra_lrc.push('\n');
            }
            continue;
        };
        let Ok(raw_line_start) = cap[1].parse::<i64>() else {
            continue;
        };
        let line_start = (raw_line_start + global_offset_ms).max(0);
        let line_dur = cap[2].parse::<i64>().unwrap_or(0).max(0);
        let body = &cap[3];

        let word_matches: Vec<_> = re_yrc_word().captures_iter(body).collect();
        let mut parsed_words = Vec::with_capacity(word_matches.len());
        for idx in 0..word_matches.len() {
            let wm = &word_matches[idx];
            let raw_w_start = wm[1].parse::<i64>().unwrap_or(raw_line_start);
            let w_start = (raw_w_start + global_offset_ms).max(0);
            let w_dur = wm[2].parse::<i64>().unwrap_or(1).max(1);
            let m0 = wm.get(0).unwrap();
            let text_start = m0.end();
            let text_end = if idx + 1 < word_matches.len() {
                word_matches[idx + 1].get(0).unwrap().start()
            } else {
                body.len()
            };
            let w_text = &body[text_start..text_end];
            if !w_text.is_empty() {
                parsed_words.push(LyricWord {
                    start_ms: w_start,
                    duration_ms: w_dur,
                    text: w_text.to_string(),
                });
            }
        }
        let words = normalize_words(parsed_words);
        let combined_text = if !words.is_empty() {
            words
                .iter()
                .map(|w| w.text.as_str())
                .collect::<String>()
                .trim()
                .to_string()
        } else {
            body.trim().to_string()
        };
        if combined_text.is_empty() {
            continue;
        }
        let end_ms = if line_dur > 0 {
            line_start + line_dur
        } else {
            words
                .last()
                .map(|w| w.start_ms + w.duration_ms)
                .unwrap_or(line_start + 4000)
        }
        .max(line_start + 200);

        raw_lines.push(LyricLine {
            start_ms: line_start,
            end_ms,
            text: combined_text,
            translation: None,
            romaji: None,
            words,
            is_duet: false,
            is_background: false,
            background_line: None,
        });
    }

    if raw_lines.is_empty() {
        let mut empty = ParsedLyrics::empty(track_id, source_type, Some("YRC"));
        empty.credits = credits;
        empty.matched_song_id = matched_song_id;
        return empty;
    }

    let text_refs: Vec<&str> = raw_lines.iter().map(|l| l.text.as_str()).collect();
    if is_pure_music_text_list(&text_refs) {
        let mut pure = ParsedLyrics::empty(track_id, source_type, Some("YRC"));
        pure.is_pure_music = true;
        pure.credits = credits;
        pure.matched_song_id = matched_song_id;
        return pure;
    }

    raw_lines.sort_by_key(|l| l.start_ms);
    let (clean_lines, all_credits) = separate_leading_credits(raw_lines, credits);

    let trans_entries = parse_timed_lrc_entries(trans_text).0;
    let roma_entries = parse_timed_lrc_entries(roma_text).0;
    let mut merged = merge_secondary_timelines(clean_lines, &trans_entries, &roma_entries, 450);

    if !inline_extra_lrc.trim().is_empty() {
        merged = merge_inline_extra_lrc(merged, &inline_extra_lrc, 450);
    }
    normalize_secondary_tracks(&mut merged);

    let has_word_timing = merged.iter().any(|l| !l.words.is_empty());
    let has_translation = merged.iter().any(|l| {
        l.translation
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
    });
    let has_romaji = merged
        .iter()
        .any(|l| l.romaji.as_deref().is_some_and(|s| !s.trim().is_empty()));

    ParsedLyrics {
        track_id: track_id.to_string(),
        source_type,
        lines: merged,
        is_synced: true,
        is_pure_music: false,
        has_word_timing,
        has_translation,
        has_romaji,
        credits: all_credits,
        matched_song_id,
        format_label: Some("YRC".to_string()),
    }
}

fn parse_lrc_bundle(
    track_id: &str,
    lrc_text: &str,
    trans_text: &str,
    roma_text: &str,
    source_type: LyricSourceType,
    matched_song_id: Option<i64>,
    format_label: &str,
) -> ParsedLyrics {
    if lrc_text.trim().is_empty() {
        let mut p = ParsedLyrics::empty(track_id, source_type, Some(format_label));
        p.matched_song_id = matched_song_id;
        return p;
    }

    let (mut timed_entries, credits, end_markers) = parse_timed_lrc_entries(lrc_text);
    if timed_entries.is_empty() {
        let plain_lines: Vec<String> = lrc_text
            .lines()
            .map(str::trim)
            .filter(|l| {
                !l.is_empty()
                    && !re_meta_tag().is_match(l)
                    && !(l.starts_with('{') && l.ends_with('}'))
            })
            .map(ToString::to_string)
            .collect();
        if plain_lines.is_empty() {
            let mut p = ParsedLyrics::empty(track_id, source_type, Some(format_label));
            p.credits = credits;
            p.matched_song_id = matched_song_id;
            return p;
        }
        let refs: Vec<&str> = plain_lines.iter().map(String::as_str).collect();
        if is_pure_music_text_list(&refs) {
            let mut p = ParsedLyrics::empty(track_id, source_type, Some(format_label));
            p.is_pure_music = true;
            p.credits = credits;
            p.matched_song_id = matched_song_id;
            return p;
        }
        let unsynced: Vec<LyricLine> = plain_lines
            .into_iter()
            .enumerate()
            .map(|(idx, text)| LyricLine {
                start_ms: (idx as i64) * 1000,
                end_ms: ((idx + 1) as i64) * 1000,
                text,
                translation: None,
                romaji: None,
                words: Vec::new(),
                is_duet: false,
                is_background: false,
                background_line: None,
            })
            .collect();
        return ParsedLyrics {
            track_id: track_id.to_string(),
            source_type,
            lines: unsynced,
            is_synced: false,
            is_pure_music: false,
            has_word_timing: false,
            has_translation: false,
            has_romaji: false,
            credits,
            matched_song_id,
            format_label: Some(format_label.to_string()),
        };
    }

    let text_refs: Vec<&str> = timed_entries.iter().map(|e| e.text.as_str()).collect();
    if is_pure_music_text_list(&text_refs) {
        let mut p = ParsedLyrics::empty(track_id, source_type, Some(format_label));
        p.is_pure_music = true;
        p.credits = credits;
        p.matched_song_id = matched_song_id;
        return p;
    }

    timed_entries.sort_by_key(|e| e.start_ms);
    let mut grouped: Vec<(LyricLine, Option<i64>, Vec<String>)> = Vec::new();
    let mut i = 0usize;
    while i < timed_entries.len() {
        let start_ms = timed_entries[i].start_ms;
        let mut same_group: Vec<&RawTimedEntry> = vec![&timed_entries[i]];
        let mut j = i + 1;
        while j < timed_entries.len() && timed_entries[j].start_ms == start_ms {
            if !same_group.iter().any(|x| x.text == timed_entries[j].text) {
                same_group.push(&timed_entries[j]);
            }
            j += 1;
        }
        let primary_idx = same_group
            .iter()
            .position(|e| !e.words.is_empty())
            .unwrap_or(0);
        let primary = same_group[primary_idx];
        let extras: Vec<String> = same_group
            .iter()
            .enumerate()
            .filter(|(idx, _)| *idx != primary_idx)
            .map(|(_, e)| e.text.clone())
            .filter(|t| !t.trim().is_empty() && *t != primary.text)
            .collect();
        grouped.push((
            LyricLine {
                start_ms: primary.start_ms,
                end_ms: primary.explicit_end_ms.unwrap_or(primary.start_ms + 5000),
                text: primary.text.clone(),
                translation: None,
                romaji: None,
                words: primary.words.clone(),
                is_duet: false,
                is_background: false,
                background_line: None,
            },
            primary.explicit_end_ms,
            extras,
        ));
        i = j;
    }

    let mut with_end_times = Vec::with_capacity(grouped.len());
    let mut per_line_extras: Vec<Vec<String>> = Vec::with_capacity(grouped.len());
    for idx in 0..grouped.len() {
        let next_start = grouped.get(idx + 1).map(|(l, _, _)| l.start_ms);
        let (mut line, explicit_word_end, extras) = grouped[idx].clone();
        let explicit_marker_end = end_markers
            .iter()
            .copied()
            .find(|&m| m > line.start_ms && next_start.is_none_or(|ns| m <= ns));
        let computed_end = if let Some(ew) = explicit_word_end.filter(|&e| e > line.start_ms) {
            ew
        } else if let Some(em) = explicit_marker_end {
            em
        } else if let Some(ns) = next_start {
            ns
        } else {
            line.start_ms + 6000
        }
        .max(line.start_ms + 500);

        line.words = finalize_enhanced_words(line.words, computed_end);
        line.end_ms = computed_end;
        with_end_times.push(line);
        per_line_extras.push(extras);
    }

    assign_grouped_secondary_lines(&mut with_end_times, &per_line_extras);

    let trans_entries = parse_timed_lrc_entries(trans_text).0;
    let roma_entries = parse_timed_lrc_entries(roma_text).0;
    let mut merged = merge_secondary_timelines(with_end_times, &trans_entries, &roma_entries, 280);
    normalize_secondary_tracks(&mut merged);

    let has_word_timing = merged.iter().any(|l| !l.words.is_empty());
    let has_translation = merged.iter().any(|l| {
        l.translation
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
    });
    let has_romaji = merged
        .iter()
        .any(|l| l.romaji.as_deref().is_some_and(|s| !s.trim().is_empty()));

    ParsedLyrics {
        track_id: track_id.to_string(),
        source_type,
        lines: merged,
        is_synced: true,
        is_pure_music: false,
        has_word_timing,
        has_translation,
        has_romaji,
        credits,
        matched_song_id,
        format_label: Some(format_label.to_string()),
    }
}

fn finalize_enhanced_words(words: Vec<LyricWord>, line_end_ms: i64) -> Vec<LyricWord> {
    if words.is_empty() || words.iter().all(|w| w.duration_ms > 0) {
        return words;
    }
    let starts: Vec<i64> = words.iter().map(|w| w.start_ms).collect();
    words
        .into_iter()
        .enumerate()
        .map(|(idx, mut w)| {
            if w.duration_ms <= 0 {
                let next_start = starts.get(idx + 1).copied().unwrap_or(line_end_ms);
                w.duration_ms = (next_start - w.start_ms).clamp(180, 4000);
            }
            w
        })
        .collect()
}

pub(crate) fn parse_timed_lrc_entries(text: &str) -> (Vec<RawTimedEntry>, Vec<String>, Vec<i64>) {
    if text.trim().is_empty() {
        return (Vec::new(), Vec::new(), Vec::new());
    }
    let global_offset_ms = extract_offset_ms(text);
    let mut entries = Vec::new();
    let mut credits = Vec::new();
    let mut empty_end_markers = Vec::new();

    for raw_line in text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('{') && trimmed.ends_with('}') {
            if let Some(c) = extract_json_credit(trimmed) {
                credits.push(c);
            }
            continue;
        }
        let matches: Vec<_> = re_lrc_tag().captures_iter(trimmed).collect();
        if matches.is_empty() {
            continue;
        }

        if is_inline_bracket_enhanced_line(trimmed, &matches) {
            if let Some(entry) =
                parse_inline_bracket_enhanced_line(trimmed, &matches, global_offset_ms)
            {
                entries.push(entry);
            }
            continue;
        }

        let raw_body = re_lrc_tag().replace_all(trimmed, "");
        if re_enhanced_word().is_match(&raw_body) {
            let base_ts = parse_lrc_tag_to_ms(&matches[0], global_offset_ms);
            let (parsed_words, explicit_end) =
                parse_angle_enhanced_words(&raw_body, base_ts, global_offset_ms);
            let normalized_words = normalize_words(parsed_words);
            let clean_text = normalized_words
                .iter()
                .map(|w| w.text.as_str())
                .collect::<String>()
                .trim()
                .to_string();
            if !clean_text.is_empty() {
                for m in &matches {
                    let line_ts = parse_lrc_tag_to_ms(m, global_offset_ms);
                    let delta = line_ts - base_ts;
                    let shifted_words = if delta == 0 {
                        normalized_words.clone()
                    } else {
                        normalized_words
                            .iter()
                            .map(|w| LyricWord {
                                start_ms: (w.start_ms + delta).max(0),
                                duration_ms: w.duration_ms,
                                text: w.text.clone(),
                            })
                            .collect()
                    };
                    let shifted_end = explicit_end.map(|e| (e + delta).max(line_ts + 100));
                    entries.push(RawTimedEntry {
                        start_ms: line_ts,
                        text: clean_text.clone(),
                        words: shifted_words,
                        explicit_end_ms: shifted_end,
                    });
                }
            }
            continue;
        }

        let lyric_text = raw_body.trim();
        for m in &matches {
            let ts = parse_lrc_tag_to_ms(m, global_offset_ms);
            if lyric_text.is_empty() {
                empty_end_markers.push(ts);
            } else {
                entries.push(RawTimedEntry {
                    start_ms: ts,
                    text: lyric_text.to_string(),
                    words: Vec::new(),
                    explicit_end_ms: None,
                });
            }
        }
    }

    empty_end_markers.sort_unstable();
    if entries.len() > 6 {
        let mut clean = Vec::with_capacity(entries.len());
        for e in entries {
            let is_leading_credit = e.start_ms <= 2000
                && CREDIT_LINE_PREFIXES.iter().any(|p| e.text.starts_with(p))
                && (e.text.contains(':') || e.text.contains('：'));
            if is_leading_credit {
                credits.push(e.text);
            } else {
                clean.push(e);
            }
        }
        return (clean, credits, empty_end_markers);
    }

    (entries, credits, empty_end_markers)
}

fn is_inline_bracket_enhanced_line(line: &str, matches: &[regex::Captures<'_>]) -> bool {
    if matches.len() < 2 {
        return false;
    }
    for idx in 0..(matches.len() - 1) {
        let start = matches[idx].get(0).unwrap().end();
        let end = matches[idx + 1].get(0).unwrap().start();
        if !line[start..end].trim().is_empty() {
            return true;
        }
    }
    false
}

fn parse_inline_bracket_enhanced_line(
    line: &str,
    matches: &[regex::Captures<'_>],
    global_offset_ms: i64,
) -> Option<RawTimedEntry> {
    let mut raw_words = Vec::new();
    let mut explicit_end = None;
    for idx in 0..matches.len() {
        let cur_start = parse_lrc_tag_to_ms(&matches[idx], global_offset_ms);
        let text_start = matches[idx].get(0).unwrap().end();
        let text_end = if idx + 1 < matches.len() {
            matches[idx + 1].get(0).unwrap().start()
        } else {
            line.len()
        };
        let segment = &line[text_start..text_end];
        let next_start = matches
            .get(idx + 1)
            .map(|m| parse_lrc_tag_to_ms(m, global_offset_ms));
        if !segment.is_empty() {
            let dur = next_start
                .filter(|&ns| ns > cur_start)
                .map(|ns| (ns - cur_start).max(1))
                .unwrap_or(0);
            raw_words.push(LyricWord {
                start_ms: cur_start,
                duration_ms: dur,
                text: segment.to_string(),
            });
        } else if idx + 1 == matches.len() && !raw_words.is_empty() {
            explicit_end = Some(cur_start);
        }
    }
    let normalized = normalize_words(raw_words);
    let full_text = normalized
        .iter()
        .map(|w| w.text.as_str())
        .collect::<String>()
        .trim()
        .to_string();
    if normalized.is_empty() || full_text.is_empty() {
        return None;
    }
    let line_start = normalized[0].start_ms;
    Some(RawTimedEntry {
        start_ms: line_start,
        text: full_text,
        words: normalized,
        explicit_end_ms: explicit_end,
    })
}

fn parse_angle_enhanced_words(
    body: &str,
    line_start_ms: i64,
    global_offset_ms: i64,
) -> (Vec<LyricWord>, Option<i64>) {
    let matches: Vec<_> = re_enhanced_word().captures_iter(body).collect();
    if matches.is_empty() {
        return (Vec::new(), None);
    }
    let mut raw_words = Vec::new();
    let mut explicit_end = None;

    let first_start = matches[0].get(0).unwrap().start();
    let leading_text = body[..first_start].trim_start();
    if !leading_text.is_empty() {
        let first_tag_ms = parse_lrc_tag_to_ms(&matches[0], global_offset_ms);
        let dur = if first_tag_ms > line_start_ms {
            (first_tag_ms - line_start_ms).max(1)
        } else {
            0
        };
        raw_words.push(LyricWord {
            start_ms: line_start_ms,
            duration_ms: dur,
            text: leading_text.to_string(),
        });
    }

    for idx in 0..matches.len() {
        let cur_start = parse_lrc_tag_to_ms(&matches[idx], global_offset_ms);
        let text_start = matches[idx].get(0).unwrap().end();
        let text_end = if idx + 1 < matches.len() {
            matches[idx + 1].get(0).unwrap().start()
        } else {
            body.len()
        };
        let segment = &body[text_start..text_end];
        let next_start = matches
            .get(idx + 1)
            .map(|m| parse_lrc_tag_to_ms(m, global_offset_ms));
        if !segment.is_empty() {
            let dur = next_start
                .filter(|&ns| ns > cur_start)
                .map(|ns| (ns - cur_start).max(1))
                .unwrap_or(0);
            raw_words.push(LyricWord {
                start_ms: cur_start,
                duration_ms: dur,
                text: segment.to_string(),
            });
        } else if idx + 1 == matches.len() && !raw_words.is_empty() {
            explicit_end = Some(cur_start);
        }
    }

    (raw_words, explicit_end)
}

fn parse_lrc_tag_to_ms(cap: &regex::Captures<'_>, global_offset_ms: i64) -> i64 {
    let mins = cap[1].parse::<i64>().unwrap_or(0);
    let secs = cap[2].parse::<i64>().unwrap_or(0);
    let frac_raw = cap.get(3).map(|m| m.as_str()).unwrap_or("");
    let millis = match frac_raw.len() {
        0 => 0,
        1 => frac_raw.parse::<i64>().unwrap_or(0) * 100,
        2 => frac_raw.parse::<i64>().unwrap_or(0) * 10,
        _ => frac_raw[..3].parse::<i64>().unwrap_or(0),
    };
    (mins * 60_000 + secs * 1000 + millis + global_offset_ms).max(0)
}

pub(crate) fn extract_offset_ms(text: &str) -> i64 {
    re_offset()
        .captures(text)
        .and_then(|c| c[1].parse::<i64>().ok())
        .unwrap_or(0)
}

pub(crate) fn looks_like_lrc_timed_line(trimmed_line: &str) -> bool {
    re_lrc_tag().is_match(trimmed_line)
}

pub(crate) fn normalize_words(words: Vec<LyricWord>) -> Vec<LyricWord> {
    if words.is_empty() {
        return Vec::new();
    }
    let mut result: Vec<LyricWord> = Vec::with_capacity(words.len());
    for word in words {
        if word.text.is_empty() {
            continue;
        }
        if word.text.trim().is_empty() {
            if let Some(prev) = result.last_mut() {
                if !prev.text.ends_with(' ') {
                    prev.text.push(' ');
                }
            }
        } else {
            result.push(word);
        }
    }
    result
}

pub(crate) fn separate_leading_credits(
    lines: Vec<LyricLine>,
    mut credits: Vec<String>,
) -> (Vec<LyricLine>, Vec<String>) {
    if lines.len() <= 6 {
        return (lines, credits);
    }
    let mut clean = Vec::with_capacity(lines.len());
    for line in lines {
        let is_leading_credit = line.start_ms <= 2000
            && CREDIT_LINE_PREFIXES
                .iter()
                .any(|p| line.text.starts_with(p))
            && (line.text.contains(':') || line.text.contains('：'));
        if is_leading_credit {
            credits.push(line.text);
        } else {
            clean.push(line);
        }
    }
    (clean, credits)
}

fn assign_grouped_secondary_lines(lines: &mut [LyricLine], per_line_extras: &[Vec<String>]) {
    let mut slot0_pairs: Vec<(&str, &str)> = Vec::new();
    let mut slot1_pairs: Vec<(&str, &str)> = Vec::new();
    for (line, extras) in lines.iter().zip(per_line_extras.iter()) {
        if let Some(s0) = extras.first() {
            slot0_pairs.push((line.text.as_str(), s0.as_str()));
        }
        if let Some(s1) = extras.get(1) {
            slot1_pairs.push((line.text.as_str(), s1.as_str()));
        }
    }
    if slot0_pairs.is_empty() {
        return;
    }

    let v0 = classify_secondary_track(&slot0_pairs);
    if slot1_pairs.is_empty() {
        for (line, extras) in lines.iter_mut().zip(per_line_extras.iter()) {
            if let Some(s0) = extras.first() {
                match v0.kind {
                    SecondaryKind::Romaji => line.romaji = Some(s0.clone()),
                    SecondaryKind::Translation => line.translation = Some(s0.clone()),
                }
            }
        }
        return;
    }

    let v1 = classify_secondary_track(&slot1_pairs);
    let slot0_is_romaji = match (v0.kind, v1.kind) {
        (SecondaryKind::Romaji, SecondaryKind::Translation) => true,
        (SecondaryKind::Translation, SecondaryKind::Romaji) => false,
        _ => v0.romaji_score >= v1.romaji_score,
    };

    for (line, extras) in lines.iter_mut().zip(per_line_extras.iter()) {
        match extras.len() {
            0 => {}
            1 => {
                let s = &extras[0];
                let lv = classify_secondary_track(&[(line.text.as_str(), s.as_str())]);
                match lv.kind {
                    SecondaryKind::Romaji => line.romaji = Some(s.clone()),
                    SecondaryKind::Translation => line.translation = Some(s.clone()),
                }
            }
            _ => {
                if slot0_is_romaji {
                    line.romaji = Some(extras[0].clone());
                    line.translation = Some(extras[1].clone());
                } else {
                    line.translation = Some(extras[0].clone());
                    line.romaji = Some(extras[1].clone());
                }
            }
        }
    }
}

pub(crate) fn merge_inline_extra_lrc(
    primary: Vec<LyricLine>,
    extra_lrc_text: &str,
    tolerance_ms: i64,
) -> Vec<LyricLine> {
    let mut entries = parse_timed_lrc_entries(extra_lrc_text).0;
    if entries.is_empty() || primary.is_empty() {
        return primary;
    }
    entries.sort_by_key(|e| e.start_ms);

    // Group inline extra entries by timestamp (supports 1 or 2 secondary tracks: translation & romaji)
    let mut slot0: Vec<RawTimedEntry> = Vec::new();
    let mut slot1: Vec<RawTimedEntry> = Vec::new();
    let mut i = 0usize;
    while i < entries.len() {
        let ts = entries[i].start_ms;
        let mut group: Vec<RawTimedEntry> = vec![entries[i].clone()];
        let mut j = i + 1;
        while j < entries.len() && entries[j].start_ms == ts {
            if !group.iter().any(|x| x.text == entries[j].text) {
                group.push(entries[j].clone());
            }
            j += 1;
        }
        if let Some(first) = group.first() {
            slot0.push(first.clone());
        }
        if let Some(second) = group.get(1) {
            slot1.push(second.clone());
        }
        i = j;
    }

    fn pair_slot<'a>(
        primary: &'a [LyricLine],
        slot: &'a [RawTimedEntry],
        tolerance_ms: i64,
    ) -> Vec<(&'a str, &'a str)> {
        let refs: Vec<&'a RawTimedEntry> = slot.iter().collect();
        primary
            .iter()
            .filter_map(|line| {
                find_nearest_entry(&refs, line.start_ms, tolerance_ms)
                    .map(|e| (line.text.as_str(), e.text.as_str()))
            })
            .collect()
    }

    let p0 = pair_slot(&primary, &slot0, tolerance_ms);
    let v0 = classify_secondary_track(&p0);
    if slot1.is_empty() {
        return match v0.kind {
            SecondaryKind::Romaji => merge_secondary_timelines(primary, &[], &slot0, tolerance_ms),
            SecondaryKind::Translation => {
                merge_secondary_timelines(primary, &slot0, &[], tolerance_ms)
            }
        };
    }

    let p1 = pair_slot(&primary, &slot1, tolerance_ms);
    let v1 = classify_secondary_track(&p1);
    let slot0_is_romaji = match (v0.kind, v1.kind) {
        (SecondaryKind::Romaji, SecondaryKind::Translation) => true,
        (SecondaryKind::Translation, SecondaryKind::Romaji) => false,
        _ => v0.romaji_score >= v1.romaji_score,
    };

    if slot0_is_romaji {
        merge_secondary_timelines(primary, &slot1, &slot0, tolerance_ms)
    } else {
        merge_secondary_timelines(primary, &slot0, &slot1, tolerance_ms)
    }
}

pub(crate) fn is_pure_music_text_list(lines: &[&str]) -> bool {
    if lines.is_empty() || lines.len() > 3 {
        return false;
    }
    lines.iter().any(|line| {
        let lower = line.to_lowercase();
        PURE_MUSIC_HINTS.iter().any(|hint| lower.contains(hint))
    })
}

fn merge_secondary_timelines(
    primary: Vec<LyricLine>,
    translations: &[RawTimedEntry],
    romajis: &[RawTimedEntry],
    tolerance_ms: i64,
) -> Vec<LyricLine> {
    if translations.is_empty() && romajis.is_empty() {
        return primary;
    }
    let mut trans_sorted: Vec<&RawTimedEntry> = translations.iter().collect();
    trans_sorted.sort_by_key(|e| e.start_ms);
    let mut roma_sorted: Vec<&RawTimedEntry> = romajis.iter().collect();
    roma_sorted.sort_by_key(|e| e.start_ms);

    primary
        .into_iter()
        .map(|mut line| {
            let matched_trans = if line
                .translation
                .as_deref()
                .is_none_or(|s| s.trim().is_empty())
                && !trans_sorted.is_empty()
            {
                find_nearest_entry(&trans_sorted, line.start_ms, tolerance_ms)
                    .map(|e| e.text.clone())
            } else {
                line.translation.clone()
            };
            let matched_roma = if line.romaji.as_deref().is_none_or(|s| s.trim().is_empty())
                && !roma_sorted.is_empty()
            {
                find_nearest_entry(&roma_sorted, line.start_ms, tolerance_ms)
                    .map(|e| e.text.clone())
            } else {
                line.romaji.clone()
            };
            line.translation = matched_trans.filter(|s| !s.trim().is_empty() && *s != line.text);
            line.romaji = matched_roma.filter(|s| !s.trim().is_empty() && *s != line.text);
            line
        })
        .collect()
}

fn find_nearest_entry<'a>(
    sorted: &[&'a RawTimedEntry],
    target_ms: i64,
    tolerance_ms: i64,
) -> Option<&'a RawTimedEntry> {
    if sorted.is_empty() {
        return None;
    }
    let mut low = 0usize;
    let mut high = sorted.len() - 1;
    while low < high {
        let mid = low + (high - low) / 2;
        if sorted[mid].start_ms < target_ms {
            low = mid + 1;
        } else {
            high = mid;
        }
    }
    let mut best: Option<&'a RawTimedEntry> = None;
    let mut best_diff = i64::MAX;
    let start_i = low.saturating_sub(1);
    let end_i = (low + 1).min(sorted.len() - 1);
    for &entry in &sorted[start_i..=end_i] {
        let diff = (entry.start_ms - target_ms).abs();
        if diff <= tolerance_ms && diff < best_diff {
            best_diff = diff;
            best = Some(entry);
        }
    }
    best
}

fn extract_json_credit(json_line: &str) -> Option<String> {
    let mut sb = String::new();
    for cap in re_json_tx().captures_iter(json_line) {
        let raw = &cap[1];
        sb.push_str(
            &raw.replace("\\\"", "\"")
                .replace("\\\\", "\\")
                .replace("\\n", " "),
        );
    }
    let trimmed = sb.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

// ===== Local Sidecar Lyrics Resolver =====

pub const PRIMARY_SIDECAR_EXTENSIONS: [&str; 8] =
    ["ttml", "yrc", "lys", "qrc", "krc", "eslrc", "elrc", "lrc"];
pub const TRANSLATION_SUFFIXES: [&str; 5] =
    [".ytlrc", ".tlyric", ".tr.lrc", ".trans.lrc", ".zh.lrc"];
pub const ROMAJI_SUFFIXES: [&str; 3] = [".yromalrc", ".romalrc", ".roma.lrc"];

pub fn compute_sidecar_signature(audio_file: &Path) -> String {
    let Some(parent) = audio_file.parent() else {
        return String::new();
    };
    let Some(base_name) = audio_file.file_stem().and_then(|s| s.to_str()) else {
        return String::new();
    };
    let Ok(entries) = fs::read_dir(parent) else {
        return String::new();
    };
    let mut relevant_suffixes: Vec<String> = PRIMARY_SIDECAR_EXTENSIONS
        .iter()
        .map(|e| format!(".{e}"))
        .collect();
    relevant_suffixes.extend(TRANSLATION_SUFFIXES.iter().map(|s| s.to_string()));
    relevant_suffixes.extend(ROMAJI_SUFFIXES.iter().map(|s| s.to_string()));

    let mut matched: Vec<(String, u128, u64)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let is_relevant = relevant_suffixes
            .iter()
            .any(|suf| name.eq_ignore_ascii_case(&format!("{base_name}{suf}")));
        if is_relevant {
            let meta = entry.metadata().ok();
            let modified = meta
                .as_ref()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis())
                .unwrap_or(0);
            let len = meta.as_ref().map(|m| m.len()).unwrap_or(0);
            matched.push((name.to_ascii_lowercase(), modified, len));
        }
    }
    matched.sort_by(|a, b| a.0.cmp(&b.0));
    matched
        .into_iter()
        .map(|(n, m, l)| format!("{n}:{m}:{l}"))
        .collect::<Vec<_>>()
        .join("|")
}

pub fn resolve_sidecar_for_audio_file(track_id: &str, audio_file: &Path) -> Option<ParsedLyrics> {
    let parent = audio_file.parent()?;
    let base_name = audio_file.file_stem()?.to_str()?;
    let files: Vec<PathBuf> = fs::read_dir(parent)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    if files.is_empty() {
        return None;
    }

    let primary_candidates: Vec<PathBuf> = PRIMARY_SIDECAR_EXTENSIONS
        .iter()
        .filter_map(|ext| {
            let expected = format!("{base_name}.{ext}");
            files
                .iter()
                .find(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.eq_ignore_ascii_case(&expected))
                })
                .cloned()
        })
        .collect();
    if primary_candidates.is_empty() {
        return None;
    }

    let mut parsed_cache: HashMap<PathBuf, ParsedLyrics> = HashMap::new();
    let mut chosen_file: Option<PathBuf> = None;
    let mut chosen_parsed: Option<ParsedLyrics> = None;

    for candidate in &primary_candidates {
        let Ok(bytes) = fs::read(candidate) else {
            continue;
        };
        let ext = candidate.extension().and_then(|s| s.to_str());
        let result = parse_local_lyrics_bytes(track_id, &bytes, ext, LyricSourceType::LocalSidecar);
        if !result.lines.is_empty() || result.is_pure_music {
            let has_words = result.has_word_timing;
            parsed_cache.insert(candidate.clone(), result.clone());
            if has_words {
                chosen_file = Some(candidate.clone());
                chosen_parsed = Some(result);
                break;
            }
            if chosen_parsed.is_none() {
                chosen_file = Some(candidate.clone());
                chosen_parsed = Some(result);
            }
        }
    }

    let mut enriched = chosen_parsed?;
    if enriched.is_pure_music {
        return Some(enriched);
    }

    if !enriched.has_translation || !enriched.has_romaji {
        let trans_text = if !enriched.has_translation {
            find_companion_text(&files, base_name, &TRANSLATION_SUFFIXES)
        } else {
            String::new()
        };
        let roma_text = if !enriched.has_romaji {
            find_companion_text(&files, base_name, &ROMAJI_SUFFIXES)
        } else {
            String::new()
        };
        if !trans_text.trim().is_empty() || !roma_text.trim().is_empty() {
            enriched = merge_external_secondary_tracks(enriched, &trans_text, &roma_text, 450);
        }
    }

    if !enriched.has_translation || !enriched.has_romaji {
        for other in &primary_candidates {
            if chosen_file.as_ref() == Some(other) {
                continue;
            }
            if enriched.has_translation && enriched.has_romaji {
                break;
            }
            let other_parsed = if let Some(cached) = parsed_cache.get(other) {
                cached.clone()
            } else if let Ok(bytes) = fs::read(other) {
                let ext = other.extension().and_then(|s| s.to_str());
                parse_local_lyrics_bytes(track_id, &bytes, ext, LyricSourceType::LocalSidecar)
            } else {
                continue;
            };
            if other_parsed.has_translation || other_parsed.has_romaji {
                enriched = merge_external_secondary_lines(enriched, &other_parsed, 450);
            }
        }
    }

    Some(enriched)
}

fn find_companion_text(files: &[PathBuf], base_name: &str, suffixes: &[&str]) -> String {
    for suffix in suffixes {
        let target = format!("{base_name}{suffix}");
        let Some(matched) = files.iter().find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case(&target))
        }) else {
            continue;
        };
        if let Ok(bytes) = fs::read(matched) {
            let text = decode_smart_charset(&bytes);
            if !text.trim().is_empty() {
                return text;
            }
        }
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lyrics::qrc_decoder::decode_qrc;
    use base64::Engine as _;
    use flate2::{Compression, write::ZlibEncoder};
    use std::io::Write;

    fn deflate_zlib(input: &[u8]) -> Vec<u8> {
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(input).unwrap();
        enc.finish().unwrap()
    }

    fn encode_krc1_binary(utf8_plain: &[u8]) -> Vec<u8> {
        let key: [u8; 16] = [
            0x40, 0x47, 0x61, 0x77, 0x5E, 0x32, 0x74, 0x47, 0x51, 0x36, 0x31, 0x2D, 0xCE, 0xD2,
            0x6E, 0x69,
        ];
        let compressed = deflate_zlib(utf8_plain);
        let mut out = Vec::with_capacity(4 + compressed.len());
        out.extend_from_slice(b"krc1");
        for (i, &b) in compressed.iter().enumerate() {
            out.push(b ^ key[i % key.len()]);
        }
        out
    }

    #[test]
    fn parse_netease_yrc_with_credits_translation_and_romaji() {
        let raw = NeteaseLyricRawResult {
            song_id: 1409311773,
            yrc: "{\"t\":0,\"c\":[{\"tx\":\"作词: \"},{\"tx\":\"Ayase\"}]}\n\
                  [4200,5000](4200,700,0)沈む(4900,850,0)ように(5850,900,0)溶けて\n\
                  [9400,4800](9400,850,0)二人(10250,700,0)だけの(11000,750,0)空が"
                .to_string(),
            ytlrc: "[00:04.25]仿佛沉沦般 仿佛融化般\n[00:09.30]只属于两人的天空".to_string(),
            yromalrc: "[00:04.20]shizumu you ni tokete\n[00:09.40]futari dake no sora ga"
                .to_string(),
            ..Default::default()
        };
        let parsed = parse_netease("ncm_1409311773", &raw, false);
        assert_eq!(parsed.source_type, LyricSourceType::NeteaseYrc);
        assert_eq!(parsed.display_source_badge(), "网易云");
        assert!(parsed.is_synced);
        assert!(!parsed.is_pure_music);
        assert!(parsed.has_word_timing);
        assert!(parsed.has_translation);
        assert!(parsed.has_romaji);
        assert_eq!(parsed.credits, vec!["作词: Ayase"]);
        assert_eq!(parsed.lines.len(), 2);

        let first = &parsed.lines[0];
        assert_eq!(first.start_ms, 4200);
        assert_eq!(first.end_ms, 9200);
        assert_eq!(first.text, "沈むように溶けて");
        assert_eq!(first.translation.as_deref(), Some("仿佛沉沦般 仿佛融化般"));
        assert_eq!(first.romaji.as_deref(), Some("shizumu you ni tokete"));
        assert_eq!(first.words.len(), 3);
        assert_eq!(first.words[0].text, "沈む");
        assert_eq!(first.words[0].duration_ms, 700);
    }

    #[test]
    fn parse_local_yrc_with_parentheses_offset_and_inline_translation() {
        let yrc = "{\"t\":0,\"c\":[{\"tx\":\"作曲: \"},{\"tx\":\"Tester\"}]}\n\
                   [offset:+200]\n\
                   [1000,3000](1000,600,0)Hello (yeah)(1600,100,0) (1700,800,0)world\n\
                   [00:01.20]你好（耶）世界";
        let parsed = parse_local_lyrics_bytes(
            "local_yrc",
            yrc.as_bytes(),
            Some("yrc"),
            LyricSourceType::LocalSidecar,
        );
        assert_eq!(parsed.format_label.as_deref(), Some("YRC"));
        assert_eq!(parsed.display_source_badge(), "本地 YRC");
        assert!(parsed.has_word_timing);
        assert!(parsed.has_translation);
        assert_eq!(parsed.credits, vec!["作曲: Tester"]);
        assert_eq!(parsed.lines.len(), 1);
        let line = &parsed.lines[0];
        assert_eq!(line.start_ms, 1200);
        assert_eq!(line.end_ms, 4200);
        assert_eq!(line.text, "Hello (yeah) world");
        assert_eq!(line.translation.as_deref(), Some("你好（耶）世界"));
        assert_eq!(line.words.len(), 2);
        assert_eq!(line.words[0].text, "Hello (yeah) ");
        assert_eq!(line.words[0].start_ms, 1200);
        assert_eq!(line.words[0].duration_ms, 600);
        assert_eq!(line.words[1].text, "world");
        assert_eq!(line.words[1].start_ms, 1900);
    }

    #[test]
    fn parse_local_yrc_netease_json_export() {
        let json_yrc = r#"{
            "yrc": { "lyric": "[2000,3000](2000,500,0)星(2500,500,0)空" },
            "ytlrc": { "lyric": "[00:02.00]Starry Sky" },
            "yromalrc": { "lyric": "[00:02.00]xing kong" }
        }"#;
        let parsed = parse_local_lyrics_bytes(
            "local_yrc_json",
            json_yrc.as_bytes(),
            Some("yrc"),
            LyricSourceType::LocalSidecar,
        );
        assert!(parsed.has_word_timing);
        assert!(parsed.has_translation);
        assert!(parsed.has_romaji);
        assert_eq!(parsed.display_source_badge(), "本地 YRC");
        assert_eq!(parsed.lines[0].text, "星空");
        assert_eq!(parsed.lines[0].translation.as_deref(), Some("Starry Sky"));
        assert_eq!(parsed.lines[0].romaji.as_deref(), Some("xing kong"));
        assert_eq!(parsed.lines[0].words.len(), 2);
    }

    #[test]
    fn parse_local_ttml_with_words_duet_background_and_itunes_metadata() {
        let ttml = r#"<?xml version="1.0" encoding="UTF-8"?>
<tt xmlns="http://www.w3.org/ns/ttml"
    xmlns:ttm="http://www.w3.org/ns/ttml#metadata"
    xmlns:itunes="http://music.apple.com/lyric-ttml-internal"
    itunes:timing="Word">
  <head>
    <metadata>
      <ttm:agent type="person" xml:id="v1"/>
      <ttm:agent type="person" xml:id="v2"/>
      <iTunesMetadata xmlns="http://music.apple.com/lyric-ttml-internal">
        <songwriters><songwriter>Ayase</songwriter></songwriters>
        <translations>
          <translation type="subtitle" xml:lang="en"><text for="L1">English fallback</text></translation>
          <translation type="subtitle" xml:lang="zh-Hans"><text for="L1">你好世界</text></translation>
        </translations>
        <transliterations>
          <transliteration xml:lang="ja-Latn"><text for="L1">he-llo wo-rld</text></transliteration>
        </transliterations>
      </iTunesMetadata>
    </metadata>
  </head>
  <body>
    <div begin="00:01.000" end="00:15.000">
      <p begin="00:01.000" end="00:05.000" ttm:agent="v1" itunes:key="L1"><span begin="00:01.000" end="00:01.600">Hello</span> <span begin="00:01.700" end="00:02.500">world</span><span ttm:role="x-bg" begin="00:02.600" end="00:04.800">(<span begin="00:02.600" end="00:03.400">oh</span> <span begin="00:03.500" end="00:04.500">yeah</span>)<span ttm:role="x-translation">哦耶</span></span></p>
      <p begin="00:06.500" end="00:10.000" ttm:agent="v2" itunes:key="L2">
        <span begin="6.5s" end="7.2s">夜</span>
        <span begin="7200ms" end="8500ms">に駆ける</span>
        <span ttm:role="x-translation" xml:lang="zh-CN">奔向夜晚</span>
        <span ttm:role="x-roman">yoru ni kakeru</span>
      </p>
    </div>
  </body>
</tt>"#;

        let parsed = parse_local_lyrics_bytes(
            "local_ttml",
            ttml.as_bytes(),
            Some("ttml"),
            LyricSourceType::LocalSidecar,
        );
        assert_eq!(parsed.format_label.as_deref(), Some("TTML"));
        assert_eq!(parsed.display_source_badge(), "本地 TTML");
        assert!(parsed.has_word_timing);
        assert!(parsed.has_translation);
        assert!(parsed.has_romaji);
        assert_eq!(parsed.credits, vec!["Songwriters: Ayase"]);
        assert_eq!(parsed.lines.len(), 2);

        let l1 = &parsed.lines[0];
        assert_eq!(l1.start_ms, 1000);
        assert_eq!(l1.end_ms, 5000);
        assert!(!l1.is_duet);
        assert_eq!(l1.text, "Hello world");
        assert_eq!(l1.translation.as_deref(), Some("你好世界"));
        assert_eq!(l1.romaji.as_deref(), Some("he-llo wo-rld"));
        assert_eq!(l1.words.len(), 2);
        assert_eq!(l1.words[0].text, "Hello ");
        assert_eq!(l1.words[0].duration_ms, 600);
        assert_eq!(l1.words[1].text, "world");
        assert_eq!(l1.words[1].start_ms, 1700);

        let bg = l1.background_line.as_ref().unwrap();
        assert!(bg.is_background);
        assert_eq!(bg.text, "(oh yeah)");
        assert_eq!(bg.translation.as_deref(), Some("哦耶"));
        assert_eq!(bg.words.len(), 2);
        assert_eq!(bg.words[0].text, "(oh ");
        assert_eq!(bg.words[1].text, "yeah)");

        let l2 = &parsed.lines[1];
        assert!(l2.is_duet);
        assert_eq!(l2.start_ms, 6500);
        assert_eq!(l2.end_ms, 10000);
        assert_eq!(l2.text, "夜に駆ける");
        assert_eq!(l2.translation.as_deref(), Some("奔向夜晚"));
        assert_eq!(l2.romaji.as_deref(), Some("yoru ni kakeru"));
        assert_eq!(l2.words[0].duration_ms, 700);
        assert_eq!(l2.words[1].start_ms, 7200);
        assert_eq!(l2.words[1].duration_ms, 1300);
    }

    #[test]
    fn parse_local_qrc_xml_plain_and_zlib_and_cloud_qq() {
        let qrc_xml = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
            <QrcInfos><LyricInfo LyricCount=\"1\">\
            <Lyric_1 LyricType=\"1\" LyricContent=\"[ti:晴天]&#10;[offset:+100]&#10;\
            [4000,2500]故(4000,400)事(4400,400)的(4800,300)&quot;小&quot;(5100,500)黄花(5600,900)&#10;\
            [7000,2000]普通逐行歌词\"/></LyricInfo></QrcInfos>";
        let parsed = parse_local_lyrics_bytes(
            "local_qrc_xml",
            qrc_xml.as_bytes(),
            Some("qrc"),
            LyricSourceType::LocalSidecar,
        );
        assert_eq!(parsed.format_label.as_deref(), Some("QRC"));
        assert_eq!(parsed.display_source_badge(), "本地 QRC");
        assert_eq!(parsed.lines.len(), 2);
        assert_eq!(parsed.lines[0].start_ms, 4100);
        assert_eq!(parsed.lines[0].text, "故事的\"小\"黄花");
        assert_eq!(parsed.lines[0].words.len(), 5);
        assert_eq!(parsed.lines[1].text, "普通逐行歌词");

        let compressed = deflate_zlib(qrc_xml.as_bytes());
        let parsed_zlib = parse_local_lyrics_bytes(
            "local_qrc_zlib",
            &compressed,
            Some("qrc"),
            LyricSourceType::LocalSidecar,
        );
        assert_eq!(parsed_zlib.lines.len(), 2);
        assert_eq!(parsed_zlib.lines[0].text, "故事的\"小\"黄花");

        // Cloud QRC XML with literal CRLF line breaks + encrypted cloud QRC
        let cloud_xml = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<QrcInfos><LyricInfo LyricCount=\"1\">\
            <Lyric_1 LyricType=\"1\" LyricContent=\"[ti:Sample]\n[offset:0]\r\n[1000,900]A &amp; (1000,300)B(1300,600)\n[3000,600]Go(3000,600)\"/></LyricInfo></QrcInfos>";
        let cloud = parse_qq_music(
            "qq_sample",
            42,
            &QqMusicLyric {
                text: cloud_xml.to_string(),
                ..Default::default()
            },
        );
        assert_eq!(cloud.format_label.as_deref(), Some("QRC"));
        assert_eq!(
            cloud.lines.iter().map(|l| l.start_ms).collect::<Vec<_>>(),
            vec![1000, 3000]
        );
        assert_eq!(cloud.lines[0].text, "A & B");

        let ciphertext =
            "d6a2be95d6447372846d5b9db9f7e78fb2c64c07079b6fa634ba44bfbfa0f5ebf8e00a48ee265cd5";
        let qrc = decode_qrc(ciphertext).unwrap();
        let res = parse_qq_music(
            "local_track",
            42,
            &QqMusicLyric {
                text: qrc,
                translation: "[00:01.00]你好".to_string(),
                romaji: String::new(),
            },
        );
        assert_eq!(res.source_type, LyricSourceType::QqMusic);
        assert_eq!(res.matched_song_id, Some(42));
        assert_eq!(res.lines[0].text, "Hello");
        assert_eq!(res.lines[0].translation.as_deref(), Some("你好"));
    }

    #[test]
    fn parse_local_krc_binary_encrypted_with_language() {
        let lang_json = r#"{"content":[{"type":1,"lyricContent":[["沉沦般融化"],["只属于两人的天空"]]},{"type":0,"lyricContent":[["shi","zu","mu"],["fu ","ta ","ri"]]}],"version":1}"#;
        let lang_b64 = base64::engine::general_purpose::STANDARD.encode(lang_json.as_bytes());
        let plain_krc = format!(
            "[ti:夜に駆ける]\n[offset:+100]\n[language:{lang_b64}]\n\
             [4000,3000]<0,500,0>沈<500,600,0>む<1100,900,0>ように\n\
             [8000,2500]<0,400,0>二<400,600,0>人<1000,800,0>だけの"
        );
        let encrypted = encode_krc1_binary(plain_krc.as_bytes());
        let parsed = parse_local_lyrics_bytes(
            "local_krc",
            &encrypted,
            Some("krc"),
            LyricSourceType::LocalSidecar,
        );
        assert_eq!(parsed.format_label.as_deref(), Some("KRC"));
        assert_eq!(parsed.display_source_badge(), "本地 KRC");
        assert_eq!(parsed.lines.len(), 2);
        let l1 = &parsed.lines[0];
        assert_eq!(l1.start_ms, 4100);
        assert_eq!(l1.end_ms, 7100);
        assert_eq!(l1.text, "沈むように");
        assert_eq!(l1.translation.as_deref(), Some("沉沦般融化"));
        assert_eq!(l1.romaji.as_deref(), Some("shi zu mu"));
        assert_eq!(l1.words[0].start_ms, 4100);
        assert_eq!(l1.words[1].start_ms, 4600);
        assert_eq!(l1.words[2].start_ms, 5200);
        assert_eq!(parsed.lines[1].romaji.as_deref(), Some("fu ta ri"));
    }

    #[test]
    fn parse_local_eslrc_lys_bilingual_gbk_and_pure_music() {
        let eslrc = "[offset:0]\n\
            [00:12.00]<00:12.00>这<00:12.35>是<00:12.70>逐<00:13.05>字<00:13.60>\n\
            [00:12.00]This is word by word\n\
            [00:15.00]Hello <00:15.40>world\n\
            [00:20.00]天[00:20.30]青[00:20.60]色[00:21.10]";
        let parsed = parse_local_lyrics_bytes(
            "local_eslrc",
            eslrc.as_bytes(),
            Some("eslrc"),
            LyricSourceType::LocalSidecar,
        );
        assert_eq!(parsed.lines.len(), 3);
        assert_eq!(parsed.lines[0].text, "这是逐字");
        assert_eq!(
            parsed.lines[0].translation.as_deref(),
            Some("This is word by word")
        );
        assert_eq!(parsed.lines[0].words.len(), 4);
        assert_eq!(parsed.lines[1].text, "Hello world");
        assert_eq!(parsed.lines[2].text, "天青色");
        assert_eq!(parsed.lines[2].words[2].duration_ms, 500);

        let lys = "[ti:Test Song]\n\
            [4]Hello (1000,400)(yeah)(1400,600)\n\
            [7](echo)(1500,700)\n\
            [5]Duet (4000,500)line(4500,600)\n\
            [6](standalone bg)(8000,900)\n\
            [00:01.00]你好（耶）\n\
            [00:04.00]对唱句";
        let parsed_lys = parse_local_lyrics_bytes(
            "local_lys",
            lys.as_bytes(),
            Some("lys"),
            LyricSourceType::LocalSidecar,
        );
        assert_eq!(parsed_lys.lines.len(), 3);
        assert_eq!(
            parsed_lys.lines[0].background_line.as_ref().unwrap().text,
            "(echo)"
        );
        assert!(parsed_lys.lines[1].is_duet);
        assert!(parsed_lys.lines[2].is_background);

        let (gbk_bytes, _, _) =
            encoding_rs::GB18030.encode("[00:12.00]Hello world\n[00:12.00]你好世界");
        let parsed_gbk =
            parse_local_lrc_bytes("local_gbk", &gbk_bytes, LyricSourceType::LocalSidecar);
        assert_eq!(parsed_gbk.lines[0].text, "Hello world");
        assert_eq!(parsed_gbk.lines[0].translation.as_deref(), Some("你好世界"));

        let pure = parse_local_lrc(
            "local_pure",
            "[00:00.00]纯音乐，请欣赏",
            LyricSourceType::LocalSidecar,
        );
        assert!(pure.is_pure_music);

        let plain = parse_local_lrc(
            "local_plain",
            "第一句歌词\n第二句歌词",
            LyricSourceType::LocalSidecar,
        );
        assert!(!plain.is_synced);
        assert_eq!(plain.lines.len(), 2);
    }

    #[test]
    fn sidecar_resolver_prefers_word_timed_and_merges_companions() {
        let dir =
            std::env::temp_dir().join(format!("busic_rust_lyrics_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let audio = dir.join("Demo Track.flac");
        fs::write(&audio, b"stub").unwrap();
        fs::write(
            dir.join("Demo Track.lrc"),
            "[00:04.20]沈むように溶けて\n[00:04.20]仿佛沉沦般融化",
        )
        .unwrap();
        fs::write(
            dir.join("Demo Track.yrc"),
            "[4200,3000](4200,700,0)沈む(4900,800,0)ように(5700,900,0)溶けて",
        )
        .unwrap();

        let sig_before = compute_sidecar_signature(&audio);
        let resolved = resolve_sidecar_for_audio_file("local_demo", &audio).unwrap();
        assert_eq!(resolved.format_label.as_deref(), Some("YRC"));
        assert!(resolved.has_word_timing);
        assert!(resolved.has_translation);
        assert_eq!(
            resolved.lines[0].translation.as_deref(),
            Some("仿佛沉沦般融化")
        );

        fs::write(
            dir.join("Demo Track.yromalrc"),
            "[00:04.20]shizumu you ni tokete",
        )
        .unwrap();
        let resolved2 = resolve_sidecar_for_audio_file("local_demo", &audio).unwrap();
        assert!(resolved2.has_romaji);
        assert_eq!(
            resolved2.lines[0].romaji.as_deref(),
            Some("shizumu you ni tokete")
        );

        let sig_after = compute_sidecar_signature(&audio);
        assert_ne!(sig_before, sig_after);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn secondary_classifier_splits_same_timestamp_lrc_and_misplaced_netease_romaji() {
        // 1. 2-line LRC where secondary is Japanese Romaji (must go to `romaji`, NOT `translation`)
        let lrc_roma = "[00:04.20]沈むように溶けてゆくように\n\
                        [00:04.20]shizumu you ni tokete yuku you ni\n\
                        [00:09.40]二人だけの空が広がる夜に\n\
                        [00:09.40]futari dake no sora ga hirogaru yoru ni";
        let parsed = parse_local_lrc("jp_roma", lrc_roma, LyricSourceType::LocalSidecar);
        assert!(parsed.has_romaji);
        assert!(!parsed.has_translation);
        assert_eq!(
            parsed.lines[0].romaji.as_deref(),
            Some("shizumu you ni tokete yuku you ni")
        );
        assert_eq!(parsed.lines[0].translation, None);

        // 2. 3-line LRC with Original + Romaji + Chinese Translation
        let lrc_3 = "[00:04.20]沈むように溶けてゆくように\n\
                     [00:04.20]shizumu you ni tokete yuku you ni\n\
                     [00:04.20]仿佛沉沦般 仿佛融化般\n\
                     [00:09.40]二人だけの空が広がる夜に\n\
                     [00:09.40]futari dake no sora ga hirogaru yoru ni\n\
                     [00:09.40]在只属于两人的天空展开的夜晚";
        let parsed3 = parse_local_lrc("jp_3", lrc_3, LyricSourceType::LocalSidecar);
        assert!(parsed3.has_romaji);
        assert!(parsed3.has_translation);
        assert_eq!(
            parsed3.lines[0].romaji.as_deref(),
            Some("shizumu you ni tokete yuku you ni")
        );
        assert_eq!(
            parsed3.lines[0].translation.as_deref(),
            Some("仿佛沉沦般 仿佛融化般")
        );

        // 3. NetEase `tlyric` accidentally holding Korean romanization while `romalrc` is empty
        let raw_ncm = NeteaseLyricRawResult {
            song_id: 999,
            lrc: "[00:10.00]사랑을 했다 우리가 만나\n[00:15.00]지우지 못할 추억이 됐다".to_string(),
            tlyric:
                "[00:10.00]sarangeul haetta uriga manna\n[00:15.00]jiuji mothal chueogi dwaetta"
                    .to_string(),
            ..Default::default()
        };
        let parsed_kr = parse_netease("ncm_999", &raw_ncm, false);
        assert!(parsed_kr.has_romaji);
        assert!(!parsed_kr.has_translation);
        assert_eq!(
            parsed_kr.lines[0].romaji.as_deref(),
            Some("sarangeul haetta uriga manna")
        );

        // 4. Inline extra LRC in YRC with both Romaji and Translation
        let yrc_both = "[4200,5000](4200,700,0)沈む(4900,850,0)ように(5850,900,0)溶けて\n\
                        [00:04.20]仿佛沉沦般融化\n\
                        [00:04.20]shizumu you ni tokete";
        let parsed_yrc = parse_local_lyrics_bytes(
            "yrc_both",
            yrc_both.as_bytes(),
            Some("yrc"),
            LyricSourceType::LocalSidecar,
        );
        assert!(parsed_yrc.has_romaji);
        assert!(parsed_yrc.has_translation);
        assert_eq!(
            parsed_yrc.lines[0].translation.as_deref(),
            Some("仿佛沉沦般融化")
        );
        assert_eq!(
            parsed_yrc.lines[0].romaji.as_deref(),
            Some("shizumu you ni tokete")
        );

        // 5. Partial selection copy helper
        let copied =
            parsed3.to_copyable_text_for_indices(&[1], crate::model::LyricSecondaryMode::Both);
        assert_eq!(
            copied,
            "二人だけの空が広がる夜に\nfutari dake no sora ga hirogaru yoru ni\n在只属于两人的天空展开的夜晚"
        );
    }
}
