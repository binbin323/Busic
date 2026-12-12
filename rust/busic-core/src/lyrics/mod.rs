pub mod classifier;
pub mod embedded;
pub mod parser;
pub mod qrc_decoder;
pub mod word_formats;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::http::sha256_prefix_hex;
use crate::i18n::is_unknown_artist_name;
use crate::lyrics::embedded::read_embedded_lyrics_from_path;
use crate::lyrics::parser::{
    LyricFormatHint, compute_sidecar_signature, merge_external_secondary_lines, parse_local_lyrics,
    parse_netease, parse_qq_music, resolve_sidecar_for_audio_file,
};
use crate::model::{AudioTrack, LyricBinding, LyricSourceType, ParsedLyrics, TrackSource};
use crate::persistence::write_atomically;

const CACHE_VERSION: i32 = 5;
const MIN_MATCH_SCORE_FALLBACK: i32 = 45;
const MIN_MATCH_SCORE_WORD_UPGRADE: i32 = 70;
const MAX_WORD_CANDIDATE_PROBES: usize = 3;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CachedLyricsDisk {
    v: i32,
    local_sig: String,
    lyrics: ParsedLyrics,
}

pub trait OnlineLyricsProvider: Send + Sync {
    fn fetch_netease_lyric(&self, song_id: i64) -> Result<parser::NeteaseLyricRawResult, String>;
    fn search_netease_songs(&self, query: &str, limit: usize) -> Result<Vec<AudioTrack>, String>;
    fn fetch_qq_lyric(&self, song_id: i64) -> Result<crate::model::QqMusicLyric, String>;
}

pub struct LyricsRepository {
    cache_dir: PathBuf,
    memory: Mutex<HashMap<String, (String, ParsedLyrics)>>,
}

impl LyricsRepository {
    pub fn new(cache_root: impl AsRef<Path>) -> Self {
        let cache_dir = cache_root.as_ref().join("lyrics_cache");
        let _ = fs::create_dir_all(&cache_dir);
        Self {
            cache_dir,
            memory: Mutex::new(HashMap::new()),
        }
    }

    pub fn load_lyrics<P: OnlineLyricsProvider>(
        &self,
        track: &AudioTrack,
        binding: Option<LyricBinding>,
        force_refresh: bool,
        embedded_override: Option<String>,
        provider: &P,
    ) -> Result<Option<ParsedLyrics>, String> {
        let cache_key = build_cache_key(&track.id, binding);
        let audio_file = if track.source == TrackSource::Local && binding.is_none() {
            track
                .file_path
                .as_deref()
                .map(PathBuf::from)
                .or_else(|| track.uri.strip_prefix("file://").map(PathBuf::from))
        } else {
            None
        };
        let local_sig = audio_file
            .as_deref()
            .map(compute_sidecar_signature)
            .unwrap_or_default();

        if !force_refresh {
            if let Some((sig, cached)) = self
                .memory
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&cache_key)
                .cloned()
            {
                if sig == local_sig {
                    return Ok(Some(cached));
                }
            }
            if let Some(cached) = self.read_disk_cache(&cache_key, &local_sig) {
                self.insert_memory(&cache_key, local_sig.clone(), cached.clone());
                return Ok(Some(cached));
            }
        }

        if let Some(b) = binding {
            let parsed = if b.source == TrackSource::QqMusic {
                let raw = provider.fetch_qq_lyric(b.song_id)?;
                parse_qq_music(&track.id, b.song_id, &raw)
            } else {
                let raw = provider.fetch_netease_lyric(b.song_id)?;
                parse_netease(&track.id, &raw, track.netease_song_id != Some(b.song_id))
            };
            if !parsed.lines.is_empty() || parsed.is_pure_music {
                self.save_cache(&cache_key, &local_sig, &parsed);
                return Ok(Some(parsed));
            }
            return Ok(None);
        }

        let resolved = match track.source {
            TrackSource::QqMusic => {
                if let Some(song_id) = track.qq_music_song_id() {
                    let raw = provider.fetch_qq_lyric(song_id)?;
                    Some(parse_qq_music(&track.id, song_id, &raw))
                } else {
                    None
                }
            }
            TrackSource::Netease => {
                let song_id = track.netease_song_id.or_else(|| {
                    track
                        .id
                        .strip_prefix("ncm_")
                        .and_then(|s| s.parse::<i64>().ok())
                });
                if let Some(id) = song_id.filter(|&id| id > 0) {
                    let raw = provider.fetch_netease_lyric(id)?;
                    let parsed = parse_netease(&track.id, &raw, false);
                    if !parsed.lines.is_empty() || parsed.is_pure_music {
                        Some(parsed)
                    } else {
                        None
                    }
                } else {
                    match_from_netease(track, MIN_MATCH_SCORE_FALLBACK, false, provider)
                }
            }
            TrackSource::Local => resolve_local_track_lyrics(
                track,
                audio_file.as_deref(),
                embedded_override,
                provider,
            ),
            TrackSource::Online => {
                match_from_netease(track, MIN_MATCH_SCORE_FALLBACK, false, provider)
            }
        };

        if let Some(ref parsed) = resolved {
            if !parsed.lines.is_empty() || parsed.is_pure_music {
                self.save_cache(&cache_key, &local_sig, parsed);
            }
        }
        Ok(resolved)
    }

    pub fn clear_cache_for_track(&self, track_id: &str, binding: Option<LyricBinding>) {
        let key = build_cache_key(track_id, binding);
        self.memory
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&key);
        let _ = fs::remove_file(self.disk_file_for_key(&key));
    }

    fn insert_memory(&self, key: &str, sig: String, lyrics: ParsedLyrics) {
        let mut map = self.memory.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() >= 64 {
            if let Some(first_key) = map.keys().next().cloned() {
                map.remove(&first_key);
            }
        }
        map.insert(key.to_string(), (sig, lyrics));
    }

    fn disk_file_for_key(&self, key: &str) -> PathBuf {
        let hash = sha256_prefix_hex(key, 12);
        self.cache_dir.join(format!("{hash}.json"))
    }

    fn save_cache(&self, key: &str, local_sig: &str, lyrics: &ParsedLyrics) {
        self.insert_memory(key, local_sig.to_string(), lyrics.clone());
        let entry = CachedLyricsDisk {
            v: CACHE_VERSION,
            local_sig: local_sig.to_string(),
            lyrics: lyrics.clone(),
        };
        if let Ok(json) = serde_json::to_string(&entry) {
            let _ = write_atomically(&self.disk_file_for_key(key), &json);
        }
    }

    fn read_disk_cache(&self, key: &str, expected_sig: &str) -> Option<ParsedLyrics> {
        let raw = fs::read_to_string(self.disk_file_for_key(key)).ok()?;
        let entry: CachedLyricsDisk = serde_json::from_str(&raw).ok()?;
        if entry.v != CACHE_VERSION || entry.local_sig != expected_sig {
            return None;
        }
        Some(entry.lyrics)
    }
}

fn resolve_local_track_lyrics<P: OnlineLyricsProvider>(
    track: &AudioTrack,
    audio_file: Option<&Path>,
    embedded_override: Option<String>,
    provider: &P,
) -> Option<ParsedLyrics> {
    let sidecar = audio_file.and_then(|f| resolve_sidecar_for_audio_file(&track.id, f));
    if sidecar.as_ref().is_some_and(|s| s.has_word_timing) {
        return sidecar;
    }

    let embedded_raw =
        embedded_override.or_else(|| audio_file.and_then(read_embedded_lyrics_from_path));
    let embedded = embedded_raw.and_then(|raw| {
        let parsed = parse_local_lyrics(
            &track.id,
            &raw,
            LyricFormatHint::Auto,
            LyricSourceType::LocalEmbedded,
        );
        if !parsed.lines.is_empty() || parsed.is_pure_music {
            Some(parsed)
        } else {
            None
        }
    });

    if let Some(emb) = embedded.clone().filter(|e| e.has_word_timing) {
        if let Some(sc) = sidecar.as_ref() {
            if !emb.has_translation || !emb.has_romaji {
                return Some(merge_external_secondary_lines(emb, sc, 450));
            }
        }
        return Some(emb);
    }

    let local_fallback = sidecar.or(embedded);
    if local_fallback.as_ref().is_some_and(|l| l.is_pure_music) {
        return local_fallback;
    }

    let Some(fallback) = local_fallback else {
        return match_from_netease(track, MIN_MATCH_SCORE_FALLBACK, false, provider);
    };

    if let Some(online_word) =
        match_from_netease(track, MIN_MATCH_SCORE_WORD_UPGRADE, true, provider)
    {
        if online_word.has_word_timing {
            if !online_word.has_translation || !online_word.has_romaji {
                return Some(merge_external_secondary_lines(online_word, &fallback, 450));
            }
            return Some(online_word);
        }
    }
    Some(fallback)
}

fn match_from_netease<P: OnlineLyricsProvider>(
    track: &AudioTrack,
    min_score: i32,
    require_word_timing: bool,
    provider: &P,
) -> Option<ParsedLyrics> {
    let clean_title = clean_query_segment(&track.title);
    if clean_title.is_empty() {
        return None;
    }
    let clean_artist = clean_query_segment(&track.artist);
    let clean_artist = if !clean_artist.is_empty() && !is_unknown_artist_name(&clean_artist) {
        clean_artist
    } else {
        String::new()
    };
    let query = if !clean_artist.is_empty() {
        format!("{clean_title} {clean_artist}")
    } else {
        clean_title.clone()
    };

    let candidates = provider.search_netease_songs(&query, 10).ok()?;
    if candidates.is_empty() {
        return None;
    }

    let mut ranked: Vec<(i64, i32)> = candidates
        .iter()
        .filter_map(|cand| {
            let song_id = cand.netease_song_id?;
            let score = score_match_candidate(track, cand, &clean_title, &clean_artist);
            if score >= min_score {
                Some((song_id, score))
            } else {
                None
            }
        })
        .collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1));

    let mut seen = std::collections::HashSet::new();
    ranked.retain(|(id, _)| seen.insert(*id));
    if ranked.is_empty() {
        return None;
    }

    let top_score = ranked[0].1;
    let threshold = min_score.max(top_score - 10);
    let mut first_valid: Option<ParsedLyrics> = None;

    for (song_id, _) in ranked
        .into_iter()
        .filter(|(_, s)| *s >= threshold)
        .take(MAX_WORD_CANDIDATE_PROBES)
    {
        let Ok(raw) = provider.fetch_netease_lyric(song_id) else {
            continue;
        };
        let parsed = parse_netease(&track.id, &raw, true);
        if parsed.lines.is_empty() && !parsed.is_pure_music {
            continue;
        }
        if parsed.has_word_timing {
            return Some(parsed);
        }
        if first_valid.is_none() {
            first_valid = Some(parsed);
        }
    }

    if require_word_timing {
        None
    } else {
        first_valid
    }
}

fn score_match_candidate(
    source: &AudioTrack,
    candidate: &AudioTrack,
    clean_source_title: &str,
    clean_source_artist: &str,
) -> i32 {
    let mut score = 0;
    let src_t = clean_source_title.to_lowercase();
    let cand_t = clean_query_segment(&candidate.title).to_lowercase();
    if src_t == cand_t {
        score += 55;
    } else if cand_t.contains(&src_t) || src_t.contains(&cand_t) {
        score += 38;
    }
    if !clean_source_artist.is_empty() {
        let src_a = clean_source_artist.to_lowercase();
        let cand_a = clean_query_segment(&candidate.artist).to_lowercase();
        if src_a == cand_a {
            score += 30;
        } else if cand_a.contains(&src_a) || src_a.contains(&cand_a) {
            score += 22;
        }
    } else {
        score += 10;
    }
    if source.duration_ms > 0 && candidate.duration_ms > 0 {
        let diff_sec = (source.duration_ms - candidate.duration_ms).abs() / 1000;
        if diff_sec <= 2 {
            score += 20;
        } else if diff_sec <= 6 {
            score += 12;
        } else if diff_sec <= 15 {
            score += 4;
        } else if diff_sec >= 40 {
            score -= 20;
        }
    }
    score
}

fn clean_query_segment(raw: &str) -> String {
    static RE_BRACKETS: OnceLock<Regex> = OnceLock::new();
    static RE_PARENS: OnceLock<Regex> = OnceLock::new();
    static RE_SPACES: OnceLock<Regex> = OnceLock::new();
    let re_b = RE_BRACKETS.get_or_init(|| Regex::new(r"\[[^\]]*\]").unwrap());
    let re_p = RE_PARENS.get_or_init(|| {
        Regex::new(r"(?i)\((?:feat\.?|ft\.?|flac|hi-res|sq|hq|无损|伴奏)[^)]*\)").unwrap()
    });
    let re_s = RE_SPACES.get_or_init(|| Regex::new(r"\s+").unwrap());
    let s1 = re_b.replace_all(raw, " ");
    let s2 = re_p.replace_all(&s1, " ");
    re_s.replace_all(&s2, " ").trim().to_string()
}

fn build_cache_key(track_id: &str, binding: Option<LyricBinding>) -> String {
    match binding {
        Some(b) if b.source == TrackSource::QqMusic => format!("{track_id}#bind_qq_{}", b.song_id),
        Some(b) => format!("{track_id}#bind_{}", b.song_id),
        None => track_id.to_string(),
    }
}
