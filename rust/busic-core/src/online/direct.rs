use serde_json::Value;
use url::Url;

use crate::http::{sha256_prefix_hex, shared_agent};
use crate::model::{AudioTrack, OnlineSourceConfig, OnlineSourceKind, TrackSource};
use crate::persistence::now_epoch_ms;

#[derive(Debug, Clone)]
pub struct OnlineFetchResult {
    pub source: OnlineSourceConfig,
    pub tracks: Vec<AudioTrack>,
    pub error_message: Option<String>,
}

pub fn fetch_online_source(source: &OnlineSourceConfig) -> OnlineFetchResult {
    let normalized_url = source.url.trim();
    if !normalized_url.starts_with("http://") && !normalized_url.starts_with("https://") {
        let msg = "Please enter a URL starting with http:// or https://".to_string();
        let mut updated = source.clone();
        updated.last_error = Some(msg.clone());
        return OnlineFetchResult {
            source: updated,
            tracks: Vec::new(),
            error_message: Some(msg),
        };
    }

    if source.kind == OnlineSourceKind::DirectAudio || looks_like_direct_audio_url(normalized_url) {
        let track = build_direct_track(source, normalized_url);
        let mut updated = source.clone();
        updated.kind = OnlineSourceKind::DirectAudio;
        updated.track_count = 1;
        updated.last_synced_epoch_ms = now_epoch_ms();
        updated.last_error = None;
        return OnlineFetchResult {
            source: updated,
            tracks: vec![track],
            error_message: None,
        };
    }

    let resp = match shared_agent()
        .get(normalized_url)
        .header("User-Agent", "Busic/1.0")
        .call()
    {
        Ok(r) => r,
        Err(e) => {
            let msg = format!("Network connection failed: {e}");
            let mut updated = source.clone();
            updated.last_error = Some(msg.chars().take(80).collect());
            return OnlineFetchResult {
                source: updated,
                tracks: Vec::new(),
                error_message: Some(msg),
            };
        }
    };

    let status = resp.status().as_u16();
    if !(200..=299).contains(&status) {
        let msg = format!("HTTP {status}");
        let mut updated = source.clone();
        updated.last_error = Some(msg.clone());
        return OnlineFetchResult {
            source: updated,
            tracks: Vec::new(),
            error_message: Some(msg),
        };
    }

    let content_type = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if content_type.starts_with("audio/") {
        let track = build_direct_track(source, normalized_url);
        let mut updated = source.clone();
        updated.kind = OnlineSourceKind::DirectAudio;
        updated.track_count = 1;
        updated.last_synced_epoch_ms = now_epoch_ms();
        updated.last_error = None;
        return OnlineFetchResult {
            source: updated,
            tracks: vec![track],
            error_message: None,
        };
    }

    let body = match resp.into_body().read_to_string() {
        Ok(s) => s.trim().to_string(),
        Err(e) => {
            let msg = format!("Read response failed: {e}");
            let mut updated = source.clone();
            updated.last_error = Some(msg.chars().take(80).collect());
            return OnlineFetchResult {
                source: updated,
                tracks: Vec::new(),
                error_message: Some(msg),
            };
        }
    };

    let tracks = if source.kind == OnlineSourceKind::JsonFeed
        || body.starts_with('[')
        || body.starts_with('{')
    {
        parse_json_feed(&body, source, normalized_url)
    } else {
        parse_m3u_playlist(&body, source, normalized_url)
    };

    if tracks.is_empty() {
        let msg = "No playable audio URLs found".to_string();
        let mut updated = source.clone();
        updated.last_error = Some(msg.clone());
        return OnlineFetchResult {
            source: updated,
            tracks: Vec::new(),
            error_message: Some(msg),
        };
    }

    let mut updated = source.clone();
    updated.track_count = tracks.len() as i32;
    updated.last_synced_epoch_ms = now_epoch_ms();
    updated.last_error = None;
    OnlineFetchResult {
        source: updated,
        tracks,
        error_message: None,
    }
}

pub fn parse_m3u_playlist(
    content: &str,
    source: &OnlineSourceConfig,
    base_url: &str,
) -> Vec<AudioTrack> {
    let mut tracks = Vec::new();
    let mut pending_duration_sec = 0i64;
    let mut pending_title = String::new();
    let mut pending_artist = String::new();
    let now_sec = now_epoch_ms() / 1000;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if line.len() >= 8 && line[..8].eq_ignore_ascii_case("#EXTINF:") {
            let meta = &line[8..];
            let dur_part = meta
                .split(',')
                .next()
                .unwrap_or("")
                .split_whitespace()
                .next()
                .unwrap_or("");
            pending_duration_sec = dur_part.parse::<i64>().unwrap_or(0).max(0);
            let label = meta.split_once(',').map(|(_, r)| r.trim()).unwrap_or("");
            if let Some((art, tit)) = label.split_once(" - ") {
                pending_artist = art.trim().to_string();
                pending_title = tit.trim().to_string();
            } else {
                pending_title = label.to_string();
                pending_artist.clear();
            }
        } else if !line.starts_with('#') {
            let resolved = resolve_url(base_url, line);
            if resolved.starts_with("http://") || resolved.starts_with("https://") {
                let (badge, is_lossless) = infer_format_from_url(&resolved);
                let fallback_name = extract_filename(&resolved);
                tracks.push(AudioTrack {
                    id: format!(
                        "online_{}",
                        sha256_prefix_hex(&format!("{}|{resolved}", source.id), 8)
                    ),
                    title: if pending_title.is_empty() {
                        fallback_name
                    } else {
                        pending_title.clone()
                    },
                    artist: if pending_artist.is_empty() {
                        source.name.clone()
                    } else {
                        pending_artist.clone()
                    },
                    album: source.name.clone(),
                    uri: resolved,
                    album_art_uri: None,
                    duration_ms: pending_duration_sec * 1000,
                    folder_name: source.name.clone(),
                    folder_path: source.url.clone(),
                    format_badge: badge.to_string(),
                    is_lossless,
                    is_hi_res: is_lossless,
                    source: TrackSource::Online,
                    source_id: Some(source.id.clone()),
                    netease_song_id: None,
                    date_added_sec: now_sec,
                    file_path: None,
                });
            }
            pending_duration_sec = 0;
            pending_title.clear();
            pending_artist.clear();
        }
    }
    tracks
}

pub fn parse_json_feed(body: &str, source: &OnlineSourceConfig, base_url: &str) -> Vec<AudioTrack> {
    let Ok(val) = serde_json::from_str::<Value>(body) else {
        return Vec::new();
    };
    let arr = if let Some(a) = val.as_array() {
        a.as_slice()
    } else if let Some(obj) = val.as_object() {
        obj.get("tracks")
            .or_else(|| obj.get("songs"))
            .or_else(|| obj.get("items"))
            .or_else(|| obj.get("data"))
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    } else {
        &[]
    };

    let now_sec = now_epoch_ms() / 1000;
    let mut tracks = Vec::new();
    for item in arr {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let raw_url = obj
            .get("url")
            .or_else(|| obj.get("src"))
            .or_else(|| obj.get("streamUrl"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if raw_url.is_empty() {
            continue;
        }
        let resolved = resolve_url(base_url, raw_url);
        let (inferred_badge, inferred_lossless) = infer_format_from_url(&resolved);
        let title = obj
            .get("title")
            .or_else(|| obj.get("name"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(|| extract_filename(&resolved));
        let artist = obj
            .get("artist")
            .or_else(|| obj.get("author"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(&source.name)
            .to_string();
        let album = obj
            .get("album")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(&source.name)
            .to_string();
        let duration_ms = obj
            .get("durationMs")
            .and_then(Value::as_i64)
            .unwrap_or_else(|| obj.get("duration").and_then(Value::as_i64).unwrap_or(0) * 1000)
            .max(0);
        let badge = obj
            .get("format")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(inferred_badge)
            .to_string();
        let upper = badge.to_ascii_uppercase();
        let cover = obj
            .get("cover")
            .or_else(|| obj.get("artwork"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);

        tracks.push(AudioTrack {
            id: format!(
                "online_{}",
                sha256_prefix_hex(&format!("{}|{resolved}", source.id), 8)
            ),
            title,
            artist,
            album,
            uri: resolved,
            album_art_uri: cover,
            duration_ms,
            folder_name: source.name.clone(),
            folder_path: source.url.clone(),
            is_lossless: inferred_lossless || upper.contains("FLAC") || upper.contains("DSD"),
            is_hi_res: inferred_lossless || upper.contains("HI-RES") || upper.contains("FLAC"),
            format_badge: badge,
            source: TrackSource::Online,
            source_id: Some(source.id.clone()),
            netease_song_id: None,
            date_added_sec: now_sec,
            file_path: None,
        });
    }
    tracks
}

fn build_direct_track(source: &OnlineSourceConfig, url: &str) -> AudioTrack {
    let (badge, is_lossless) = infer_format_from_url(url);
    AudioTrack {
        id: format!(
            "online_{}",
            sha256_prefix_hex(&format!("{}|{url}", source.id), 8)
        ),
        title: if source.name.trim().is_empty() {
            extract_filename(url)
        } else {
            source.name.clone()
        },
        artist: "Online Library".to_string(),
        album: if source.name.trim().is_empty() {
            "Online Single".to_string()
        } else {
            source.name.clone()
        },
        uri: url.to_string(),
        album_art_uri: None,
        duration_ms: 0,
        folder_name: "Direct Link".to_string(),
        folder_path: url.to_string(),
        format_badge: badge.to_string(),
        is_lossless,
        is_hi_res: is_lossless,
        source: TrackSource::Online,
        source_id: Some(source.id.clone()),
        netease_song_id: None,
        date_added_sec: now_epoch_ms() / 1000,
        file_path: None,
    }
}

fn looks_like_direct_audio_url(url: &str) -> bool {
    let clean = url
        .split('?')
        .next()
        .unwrap_or(url)
        .split('#')
        .next()
        .unwrap_or(url)
        .to_ascii_lowercase();
    [
        ".mp3", ".flac", ".wav", ".m4a", ".aac", ".ogg", ".opus", ".alac", ".dsf",
    ]
    .iter()
    .any(|ext| clean.ends_with(ext))
}

fn infer_format_from_url(url: &str) -> (&'static str, bool) {
    let clean = url
        .split('?')
        .next()
        .unwrap_or(url)
        .split('#')
        .next()
        .unwrap_or(url)
        .to_ascii_lowercase();
    if clean.ends_with(".flac") {
        ("FLAC", true)
    } else if clean.ends_with(".wav") {
        ("WAV", true)
    } else if clean.ends_with(".dsf") || clean.ends_with(".dff") {
        ("DSD", true)
    } else if clean.ends_with(".alac") {
        ("ALAC", true)
    } else if clean.ends_with(".m4a") || clean.ends_with(".aac") {
        ("AAC", false)
    } else if clean.ends_with(".opus") {
        ("OPUS", false)
    } else if clean.ends_with(".ogg") {
        ("OGG", false)
    } else if clean.ends_with(".mp3") {
        ("MP3", false)
    } else {
        ("Online", false)
    }
}

fn resolve_url(base_url: &str, target: &str) -> String {
    Url::parse(base_url)
        .and_then(|b| b.join(target))
        .map(|u| u.to_string())
        .unwrap_or_else(|_| target.to_string())
}

fn extract_filename(url: &str) -> String {
    let raw = url
        .split('?')
        .next()
        .unwrap_or(url)
        .split('#')
        .next()
        .unwrap_or(url)
        .rsplit('/')
        .next()
        .unwrap_or("");
    let stem = raw.rsplit_once('.').map(|(s, _)| s).unwrap_or(raw);
    if stem.trim().is_empty() {
        "Online Audio".to_string()
    } else {
        stem.to_string()
    }
}
