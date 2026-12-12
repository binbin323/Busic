use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::sync::OnceLock;

use base64::Engine as _;
use flate2::read::ZlibDecoder;
use regex::Regex;
use roxmltree::{Document, Node};

use crate::lyrics::classifier::normalize_secondary_tracks;
use crate::lyrics::parser::{
    decode_smart_charset, extract_offset_ms, is_pure_music_text_list, looks_like_lrc_timed_line,
    merge_inline_extra_lrc, normalize_words, separate_leading_credits,
};
use crate::model::{LyricLine, LyricSourceType, LyricWord, ParsedLyrics};

const MAX_INFLATED_BYTES: usize = 4 * 1024 * 1024;

// Standard Kugou KRC1 16-byte XOR key: "@Gaw^2tGQ61-ÎÒni"
const KRC_XOR_KEY: [u8; 16] = [
    0x40, 0x47, 0x61, 0x77, 0x5E, 0x32, 0x74, 0x47, 0x51, 0x36, 0x31, 0x2D, 0xCE, 0xD2, 0x6E, 0x69,
];

fn re_line_ms() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"^\[(-?\d+),(-?\d+)\](.*)$").unwrap())
}

fn re_krc_word() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"<(-?\d+),(-?\d+)(?:,-?\d+)?>").unwrap())
}

fn re_krc_lang() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"(?i)^\[language:([^\]]+)\]$").unwrap())
}

fn re_postfix_word() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"\((-?\d+),(-?\d+)(?:,-?\d+)?\)").unwrap())
}

fn re_lys_prop() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"^\[(\d+)\](.*)$").unwrap())
}

fn re_qrc_attr_dq() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r#"(?s)(\bLyricContent\s*=\s*)"([^"]*)""#).unwrap())
}

fn re_qrc_attr_sq() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"(?s)(\bLyricContent\s*=\s*)'([^']*)'").unwrap())
}

fn re_ttml_hms() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"^(\d+):(\d{1,2}):(\d{1,2})(?:[.,](\d+))?$").unwrap())
}

fn re_ttml_ms() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"^(\d+):(\d{1,2})(?:[.,](\d+))?$").unwrap())
}

fn re_ttml_offset() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"(?i)^(\d+(?:[.,]\d+)?)(ms|s|m|h)?$").unwrap())
}

fn re_latin_romaji() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"^[A-Za-z0-9'\-.,!?]+$").unwrap())
}

fn re_ws_newlines() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"[\r\n\t]+").unwrap())
}

fn re_xml_num_entity() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"&#(x?[0-9a-fA-F]+);").unwrap())
}

pub fn is_krc_binary(bytes: &[u8]) -> bool {
    bytes.len() >= 8 && &bytes[0..4] == b"krc1"
}

pub fn decode_krc_bytes(bytes: &[u8]) -> Option<String> {
    if !is_krc_binary(bytes) {
        return None;
    }
    let mut xored = vec![0u8; bytes.len() - 4];
    for i in 0..xored.len() {
        xored[i] = bytes[i + 4] ^ KRC_XOR_KEY[i % KRC_XOR_KEY.len()];
    }
    let inflated = inflate_zlib(&xored)?;
    Some(decode_smart_charset(&inflated))
}

pub fn try_inflate_zlib_bytes(bytes: &[u8]) -> Option<String> {
    if bytes.len() < 6 {
        return None;
    }
    let b0 = bytes[0] as usize;
    let b1 = bytes[1] as usize;
    if (b0 & 0x0F) != 8 || ((b0 << 8) | b1) % 31 != 0 {
        return None;
    }
    let inflated = inflate_zlib(bytes)?;
    Some(decode_smart_charset(&inflated))
}

fn inflate_zlib(input: &[u8]) -> Option<Vec<u8>> {
    let mut decoder = ZlibDecoder::new(input);
    let mut out = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        match decoder.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if out.len() + n > MAX_INFLATED_BYTES {
                    return None;
                }
                out.extend_from_slice(&buf[..n]);
            }
            Err(_) => return None,
        }
    }
    if out.is_empty() { None } else { Some(out) }
}

// ===== KRC (Kugou) =====

pub fn parse_krc(track_id: &str, krc_text: &str, source_type: LyricSourceType) -> ParsedLyrics {
    let global_offset_ms = extract_offset_ms(krc_text);
    let mut translations_by_line: Vec<Option<String>> = Vec::new();
    let mut romajis_by_line: Vec<Option<String>> = Vec::new();

    let mut raw_lines = Vec::new();
    let mut extra_lrc = String::new();

    for raw_line in krc_text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(cap) = re_krc_lang().captures(trimmed) {
            let (tr, ro) = decode_krc_language_payload(cap[1].trim());
            if !tr.is_empty() {
                translations_by_line = tr;
            }
            if !ro.is_empty() {
                romajis_by_line = ro;
            }
            continue;
        }
        if let Some(cap) = re_line_ms().captures(trimmed) {
            let Ok(raw_start) = cap[1].parse::<i64>() else {
                continue;
            };
            let line_dur = cap[2].parse::<i64>().unwrap_or(0).max(0);
            let line_start = (raw_start + global_offset_ms).max(0);
            let body = &cap[3];

            let word_matches: Vec<_> = re_krc_word().captures_iter(body).collect();
            let mut parsed_words = Vec::with_capacity(word_matches.len());
            for idx in 0..word_matches.len() {
                let wm = &word_matches[idx];
                let w_offset = wm[1].parse::<i64>().unwrap_or(0);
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
                        start_ms: (line_start + w_offset).max(0),
                        duration_ms: w_dur,
                        text: w_text.to_string(),
                    });
                }
            }

            let words = normalize_words(parsed_words);
            let text = if !words.is_empty() {
                words
                    .iter()
                    .map(|w| w.text.as_str())
                    .collect::<String>()
                    .trim()
                    .to_string()
            } else {
                body.trim().to_string()
            };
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
                text,
                translation: None,
                romaji: None,
                words,
                is_duet: false,
                is_background: false,
                background_line: None,
            });
        } else if looks_like_lrc_timed_line(trimmed) {
            extra_lrc.push_str(trimmed);
            extra_lrc.push('\n');
        }
    }

    if raw_lines.is_empty() {
        return ParsedLyrics::empty(track_id, source_type, Some("KRC"));
    }

    let mut bound = Vec::new();
    for (idx, mut line) in raw_lines.into_iter().enumerate() {
        if line.text.trim().is_empty() {
            continue;
        }
        let tr = translations_by_line
            .get(idx)
            .and_then(|o| o.as_ref())
            .filter(|s| !s.trim().is_empty() && **s != line.text)
            .cloned();
        let ro = romajis_by_line
            .get(idx)
            .and_then(|o| o.as_ref())
            .filter(|s| !s.trim().is_empty() && **s != line.text)
            .cloned();
        line.translation = tr;
        line.romaji = ro;
        bound.push(line);
    }

    finalize_word_parsed_lines(track_id, bound, Vec::new(), &extra_lrc, source_type, "KRC")
}

fn decode_krc_language_payload(b64_payload: &str) -> (Vec<Option<String>>, Vec<Option<String>>) {
    let cleaned: String = b64_payload.chars().filter(|c| !c.is_whitespace()).collect();
    let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(&cleaned) else {
        return (Vec::new(), Vec::new());
    };
    let json_text = decode_smart_charset(&decoded);
    let Ok(root) = serde_json::from_str::<serde_json::Value>(&json_text) else {
        return (Vec::new(), Vec::new());
    };
    let Some(content_arr) = root.get("content").and_then(|v| v.as_array()) else {
        return (Vec::new(), Vec::new());
    };
    let mut translations = Vec::new();
    let mut romajis = Vec::new();
    for item in content_arr {
        let Some(typ) = item.get("type").and_then(|v| v.as_i64()) else {
            continue;
        };
        let Some(rows) = item.get("lyricContent").and_then(|v| v.as_array()) else {
            continue;
        };
        let extracted: Vec<Option<String>> = rows
            .iter()
            .map(|row| {
                let parts: Vec<String> = row
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(ToString::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                join_krc_language_row(&parts, typ == 0)
            })
            .collect();
        match typ {
            1 if translations.is_empty() => translations = extracted,
            0 if romajis.is_empty() => romajis = extracted,
            _ => {}
        }
    }
    (translations, romajis)
}

fn join_krc_language_row(parts: &[String], is_romaji: bool) -> Option<String> {
    if parts.is_empty() {
        return None;
    }
    if !is_romaji {
        let joined = parts.concat();
        let trimmed = joined.trim();
        return if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        };
    }
    let non_empty: Vec<&str> = parts
        .iter()
        .map(|s| s.as_str())
        .filter(|s| !s.is_empty())
        .collect();
    if non_empty.is_empty() {
        return None;
    }
    let already_spaced = non_empty
        .iter()
        .any(|s| s.starts_with(' ') || s.ends_with(' '));
    let latin_count = non_empty
        .iter()
        .filter(|s| re_latin_romaji().is_match(s))
        .count();
    let needs_space_join =
        !already_spaced && non_empty.len() > 1 && latin_count * 2 >= non_empty.len();
    let joined = if needs_space_join {
        non_empty.join(" ")
    } else {
        non_empty.concat()
    };
    let trimmed = joined.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

// ===== QRC (QQ Music) =====

pub fn parse_qrc(track_id: &str, qrc_text: &str, source_type: LyricSourceType) -> ParsedLyrics {
    let content = extract_qrc_content(qrc_text);
    let global_offset_ms = extract_offset_ms(&content);
    let mut raw_lines = Vec::new();
    let mut extra_lrc = String::new();

    for raw_line in content.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(cap) = re_line_ms().captures(trimmed) {
            let Ok(raw_start) = cap[1].parse::<i64>() else {
                continue;
            };
            let line_dur = cap[2].parse::<i64>().unwrap_or(0).max(0);
            let line_start = (raw_start + global_offset_ms).max(0);
            let body = &cap[3];

            let parsed_words =
                parse_postfix_syllables(body, global_offset_ms, Some(raw_start), Some(line_dur));
            let words = normalize_words(parsed_words);
            let text = if !words.is_empty() {
                words
                    .iter()
                    .map(|w| w.text.as_str())
                    .collect::<String>()
                    .trim()
                    .to_string()
            } else {
                body.trim().to_string()
            };
            if text.is_empty() {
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
                text,
                translation: None,
                romaji: None,
                words,
                is_duet: false,
                is_background: false,
                background_line: None,
            });
        } else if looks_like_lrc_timed_line(trimmed) {
            extra_lrc.push_str(trimmed);
            extra_lrc.push('\n');
        }
    }

    if raw_lines.is_empty() {
        return ParsedLyrics::empty(track_id, source_type, Some("QRC"));
    }

    finalize_word_parsed_lines(
        track_id,
        raw_lines,
        Vec::new(),
        &extra_lrc,
        source_type,
        "QRC",
    )
}

fn extract_qrc_content(raw: &str) -> String {
    let trimmed = raw.trim().trim_start_matches('\u{FEFF}');
    if !trimmed.to_ascii_lowercase().contains("lyriccontent") {
        return trimmed.to_string();
    }

    let escaped_dq = re_qrc_attr_dq().replace_all(trimmed, |caps: &regex::Captures| {
        let prefix = &caps[1];
        let body = caps[2]
            .replace("\r\n", "&#10;")
            .replace('\r', "&#10;")
            .replace('\n', "&#10;");
        format!("{prefix}\"{body}\"")
    });
    let escaped_all = re_qrc_attr_sq().replace_all(&escaped_dq, |caps: &regex::Captures| {
        let prefix = &caps[1];
        let body = caps[2]
            .replace("\r\n", "&#10;")
            .replace('\r', "&#10;")
            .replace('\n', "&#10;");
        format!("{prefix}'{body}'")
    });

    if let Ok(doc) = Document::parse(&escaped_all) {
        let mut best: Option<String> = None;
        for node in doc.descendants().filter(|n| n.is_element()) {
            if let Some(attr) = node
                .attribute("LyricContent")
                .filter(|s| !s.trim().is_empty())
            {
                let lyric_type = node.attribute("LyricType").unwrap_or("");
                if lyric_type == "1" || node.tag_name().name().eq_ignore_ascii_case("Lyric_1") {
                    return attr.to_string();
                }
                if best.is_none() {
                    best = Some(attr.to_string());
                }
            }
        }
        if let Some(found) = best {
            return found;
        }
    }

    if let Some(cap) = re_qrc_attr_dq()
        .captures(trimmed)
        .or_else(|| re_qrc_attr_sq().captures(trimmed))
    {
        return decode_xml_entities(&cap[2]);
    }
    trimmed.to_string()
}

// ===== LYS (Lyricify Syllable) =====

pub fn parse_lys(track_id: &str, lys_text: &str, source_type: LyricSourceType) -> ParsedLyrics {
    let global_offset_ms = extract_offset_ms(lys_text);
    let mut raw_lines = Vec::new();
    let mut extra_lrc = String::new();

    for raw_line in lys_text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(cap) = re_lys_prop().captures(trimmed) {
            let prop = cap[1].parse::<i32>().unwrap_or(0);
            let body = &cap[2];
            let parsed_words = parse_postfix_syllables(body, global_offset_ms, None, None);
            let words = normalize_words(parsed_words);
            if words.is_empty() {
                continue;
            }
            let text = words
                .iter()
                .map(|w| w.text.as_str())
                .collect::<String>()
                .trim()
                .to_string();
            if text.is_empty() {
                continue;
            }
            let line_start = words[0].start_ms;
            let line_end = words
                .iter()
                .map(|w| w.start_ms + w.duration_ms)
                .max()
                .unwrap_or(line_start)
                .max(line_start + 200);
            let is_background = (6..=8).contains(&prop);
            let is_duet = (0..=8).contains(&prop) && (prop % 3 == 2);
            raw_lines.push(LyricLine {
                start_ms: line_start,
                end_ms: line_end,
                text,
                translation: None,
                romaji: None,
                words,
                is_duet,
                is_background,
                background_line: None,
            });
        } else if !trimmed.starts_with('[') && re_postfix_word().is_match(trimmed) {
            let words = normalize_words(parse_postfix_syllables(
                trimmed,
                global_offset_ms,
                None,
                None,
            ));
            let text = words
                .iter()
                .map(|w| w.text.as_str())
                .collect::<String>()
                .trim()
                .to_string();
            if !words.is_empty() && !text.is_empty() {
                let line_start = words[0].start_ms;
                let line_end = words
                    .iter()
                    .map(|w| w.start_ms + w.duration_ms)
                    .max()
                    .unwrap_or(line_start)
                    .max(line_start + 200);
                raw_lines.push(LyricLine {
                    start_ms: line_start,
                    end_ms: line_end,
                    text,
                    translation: None,
                    romaji: None,
                    words,
                    is_duet: false,
                    is_background: false,
                    background_line: None,
                });
            }
        } else if looks_like_lrc_timed_line(trimmed) {
            extra_lrc.push_str(trimmed);
            extra_lrc.push('\n');
        }
    }

    if raw_lines.is_empty() {
        return ParsedLyrics::empty(track_id, source_type, Some("LYS"));
    }

    raw_lines.sort_by_key(|l| l.start_ms);
    let attached = attach_overlapping_background_lines(raw_lines);
    finalize_word_parsed_lines(
        track_id,
        attached,
        Vec::new(),
        &extra_lrc,
        source_type,
        "LYS",
    )
}

fn parse_postfix_syllables(
    body: &str,
    offset_ms: i64,
    fallback_line_start_ms: Option<i64>,
    fallback_line_dur_ms: Option<i64>,
) -> Vec<LyricWord> {
    let matches: Vec<_> = re_postfix_word().captures_iter(body).collect();
    if matches.is_empty() {
        return Vec::new();
    }
    let mut raw_words: Vec<(i64, i64, String)> = Vec::with_capacity(matches.len());
    let mut cursor = 0usize;
    for m in &matches {
        let w_start = m[1].parse::<i64>().unwrap_or(0);
        let w_dur = m[2].parse::<i64>().unwrap_or(1).max(1);
        let m0 = m.get(0).unwrap();
        let text = &body[cursor..m0.start()];
        cursor = m0.end();
        if !text.is_empty() {
            raw_words.push((w_start, w_dur, text.to_string()));
        }
    }
    if raw_words.is_empty() {
        return Vec::new();
    }
    let treat_as_relative = fallback_line_start_ms.is_some_and(|fls| {
        fls >= 1000
            && raw_words.iter().all(|(s, _, _)| *s < fls)
            && fallback_line_dur_ms.is_none_or(|fld| {
                fld <= 0 || raw_words.iter().map(|(s, d, _)| s + d).max().unwrap_or(0) <= fld + 1000
            })
    });
    let base = if treat_as_relative {
        fallback_line_start_ms.unwrap_or(0)
    } else {
        0
    };
    raw_words
        .into_iter()
        .map(|(s, d, t)| LyricWord {
            start_ms: (base + s + offset_ms).max(0),
            duration_ms: d.max(1),
            text: t,
        })
        .collect()
}

fn attach_overlapping_background_lines(sorted: Vec<LyricLine>) -> Vec<LyricLine> {
    let mut result: Vec<LyricLine> = Vec::with_capacity(sorted.len());
    for line in sorted {
        if line.is_background {
            if let Some(prev) = result.last_mut() {
                let overlaps = !prev.is_background
                    && prev.background_line.is_none()
                    && line.start_ms >= prev.start_ms
                    && line.start_ms < prev.end_ms - 100
                    && line.end_ms <= prev.end_ms + 1500;
                if overlaps {
                    prev.end_ms = prev.end_ms.max(line.end_ms);
                    prev.background_line = Some(Box::new(line));
                    continue;
                }
            }
        }
        result.push(line);
    }
    result
}

// ===== TTML (Apple Music / AMLL) =====

struct TtmlHeadMetadata {
    primary_agent_id: Option<String>,
    duet_agent_ids: HashSet<String>,
    other_agent_ids: HashSet<String>,
    credits: Vec<String>,
    translations_by_key: HashMap<String, String>,
    romajis_by_key: HashMap<String, String>,
}

struct TtmlContentResult {
    words: Vec<LyricWord>,
    plain_text: String,
    translation: Option<String>,
    romaji: Option<String>,
    background_line: Option<LyricLine>,
}

pub fn parse_ttml(track_id: &str, ttml_text: &str, source_type: LyricSourceType) -> ParsedLyrics {
    let cleaned = ttml_text.trim().trim_start_matches('\u{FEFF}');
    let Ok(doc) = Document::parse(cleaned) else {
        return ParsedLyrics::empty(track_id, source_type, Some("TTML"));
    };
    let root = doc.root_element();
    let head_meta = parse_ttml_head_metadata(root);

    let body_el = find_elements_by_local_name(root, "body").into_iter().next();
    let p_elements = find_elements_by_local_name(body_el.unwrap_or(root), "p");

    let mut observed_agents: Vec<String> = Vec::new();
    let mut raw_lines: Vec<LyricLine> = Vec::new();

    for p in p_elements {
        let p_begin = parse_ttml_time_ms(get_attr(p, "begin"));
        let p_end = parse_ttml_time_ms(get_attr(p, "end"));
        let agent = get_attr(p, "agent")
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(a) = agent {
            if !observed_agents.iter().any(|x| x == a) {
                observed_agents.push(a.to_string());
            }
        }
        let key = get_attr(p, "key")
            .or_else(|| get_attr(p, "id"))
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let content = parse_ttml_container(p, true);
        let words = normalize_words(content.words);
        let main_text = if !words.is_empty() {
            words
                .iter()
                .map(|w| w.text.as_str())
                .collect::<String>()
                .trim()
                .to_string()
        } else {
            content.plain_text.trim().to_string()
        };

        let Some(line_start) = p_begin
            .or_else(|| words.first().map(|w| w.start_ms))
            .or_else(|| content.background_line.as_ref().map(|b| b.start_ms))
        else {
            continue;
        };
        let line_end = p_end
            .or_else(|| words.iter().map(|w| w.start_ms + w.duration_ms).max())
            .or_else(|| content.background_line.as_ref().map(|b| b.end_ms))
            .unwrap_or(line_start + 4000)
            .max(line_start + 200);

        let trans = content
            .translation
            .or_else(|| key.and_then(|k| head_meta.translations_by_key.get(k).cloned()));
        let roma = content
            .romaji
            .or_else(|| key.and_then(|k| head_meta.romajis_by_key.get(k).cloned()));
        let is_duet = is_ttml_duet_agent(agent, &head_meta, &observed_agents);

        if main_text.is_empty() {
            if let Some(mut bg_only) = content.background_line {
                if !bg_only.text.trim().is_empty() {
                    if bg_only.start_ms <= 0 {
                        bg_only.start_ms = line_start;
                    }
                    bg_only.end_ms = bg_only.end_ms.max(line_start + 200);
                    if bg_only.translation.is_none() {
                        bg_only.translation = trans.filter(|t| *t != bg_only.text);
                    }
                    if bg_only.romaji.is_none() {
                        bg_only.romaji = roma.filter(|r| *r != bg_only.text);
                    }
                    bg_only.is_duet = is_duet;
                    bg_only.is_background = true;
                    raw_lines.push(bg_only);
                }
            }
            continue;
        }

        let resolved_bg = content.background_line.and_then(|mut bg| {
            if bg.text.trim().is_empty() {
                return None;
            }
            if bg.start_ms < 0 {
                bg.start_ms = line_start;
            }
            bg.end_ms = bg.end_ms.max(bg.start_ms + 200);
            bg.is_duet = is_duet;
            bg.is_background = true;
            Some(Box::new(bg))
        });

        let final_end = line_end.max(resolved_bg.as_ref().map_or(line_end, |b| b.end_ms));
        raw_lines.push(LyricLine {
            start_ms: line_start,
            end_ms: final_end,
            text: main_text.clone(),
            translation: trans.filter(|t| !t.trim().is_empty() && *t != main_text),
            romaji: roma.filter(|r| !r.trim().is_empty() && *r != main_text),
            words,
            is_duet,
            is_background: false,
            background_line: resolved_bg,
        });
    }

    if raw_lines.is_empty() {
        let mut empty = ParsedLyrics::empty(track_id, source_type, Some("TTML"));
        empty.credits = head_meta.credits;
        return empty;
    }

    let texts: Vec<&str> = raw_lines.iter().map(|l| l.text.as_str()).collect();
    if is_pure_music_text_list(&texts) {
        let mut pure = ParsedLyrics::empty(track_id, source_type, Some("TTML"));
        pure.is_pure_music = true;
        pure.credits = head_meta.credits;
        return pure;
    }

    raw_lines.sort_by_key(|l| l.start_ms);
    normalize_secondary_tracks(&mut raw_lines);
    let has_word_timing = raw_lines.iter().any(|l| {
        !l.words.is_empty()
            || l.background_line
                .as_ref()
                .is_some_and(|bg| !bg.words.is_empty())
    });
    let has_translation = raw_lines.iter().any(|l| {
        l.translation
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
            || l.background_line
                .as_ref()
                .and_then(|bg| bg.translation.as_deref())
                .is_some_and(|s| !s.trim().is_empty())
    });
    let has_romaji = raw_lines.iter().any(|l| {
        l.romaji.as_deref().is_some_and(|s| !s.trim().is_empty())
            || l.background_line
                .as_ref()
                .and_then(|bg| bg.romaji.as_deref())
                .is_some_and(|s| !s.trim().is_empty())
    });

    ParsedLyrics {
        track_id: track_id.to_string(),
        source_type,
        lines: raw_lines,
        is_synced: true,
        is_pure_music: false,
        has_word_timing,
        has_translation,
        has_romaji,
        credits: head_meta.credits,
        matched_song_id: None,
        format_label: Some("TTML".to_string()),
    }
}

fn parse_ttml_head_metadata(root: Node) -> TtmlHeadMetadata {
    let Some(head) = find_elements_by_local_name(root, "head").into_iter().next() else {
        return TtmlHeadMetadata {
            primary_agent_id: None,
            duet_agent_ids: HashSet::new(),
            other_agent_ids: HashSet::new(),
            credits: Vec::new(),
            translations_by_key: HashMap::new(),
            romajis_by_key: HashMap::new(),
        };
    };

    let mut person_agents = Vec::new();
    let mut other_agents = HashSet::new();
    for agent_el in find_elements_by_local_name(head, "agent") {
        let Some(id) = get_attr(agent_el, "id")
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let typ = get_attr(agent_el, "type")
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if typ == "other" || typ == "group" {
            other_agents.insert(id.to_string());
        } else {
            person_agents.push(id.to_string());
        }
    }
    let primary_agent = if person_agents.iter().any(|a| a == "v1") {
        Some("v1".to_string())
    } else {
        person_agents.first().cloned()
    };
    let duet_agents: HashSet<String> = person_agents
        .into_iter()
        .filter(|a| primary_agent.as_deref() != Some(a.as_str()))
        .collect();

    let mut credits = Vec::new();
    let songwriters: Vec<String> = find_elements_by_local_name(head, "songwriter")
        .into_iter()
        .filter_map(|el| {
            let t = extract_flattened_node_text(el);
            let tr = t.trim();
            if tr.is_empty() {
                None
            } else {
                Some(tr.to_string())
            }
        })
        .collect();
    if !songwriters.is_empty() {
        credits.push(format!("Songwriters: {}", songwriters.join(" / ")));
    }

    let mut trans_candidates: Vec<(String, HashMap<String, String>)> = Vec::new();
    for tr_block in find_elements_by_local_name(head, "translation") {
        let lang = get_attr(tr_block, "lang")
            .unwrap_or("")
            .to_ascii_lowercase();
        let mut map = HashMap::new();
        for text_el in find_elements_by_local_name(tr_block, "text") {
            let Some(for_key) = get_attr(text_el, "for")
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let val = extract_flattened_node_text(text_el).trim().to_string();
            if !val.is_empty() {
                map.insert(for_key.to_string(), val);
            }
        }
        if !map.is_empty() {
            trans_candidates.push((lang, map));
        }
    }
    let best_translations = select_preferred_language_map(trans_candidates);

    let mut romaji_candidates: Vec<(String, HashMap<String, String>)> = Vec::new();
    for ro_block in find_elements_by_local_name(head, "transliteration") {
        let lang = get_attr(ro_block, "lang")
            .unwrap_or("")
            .to_ascii_lowercase();
        let mut map = HashMap::new();
        for text_el in find_elements_by_local_name(ro_block, "text") {
            let Some(for_key) = get_attr(text_el, "for")
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let val = extract_flattened_node_text(text_el).trim().to_string();
            if !val.is_empty() {
                map.insert(for_key.to_string(), val);
            }
        }
        if !map.is_empty() {
            romaji_candidates.push((lang, map));
        }
    }
    let best_romajis = romaji_candidates
        .into_iter()
        .next()
        .map(|(_, m)| m)
        .unwrap_or_default();

    TtmlHeadMetadata {
        primary_agent_id: primary_agent,
        duet_agent_ids: duet_agents,
        other_agent_ids: other_agents,
        credits,
        translations_by_key: best_translations,
        romajis_by_key: best_romajis,
    }
}

fn select_preferred_language_map(
    candidates: Vec<(String, HashMap<String, String>)>,
) -> HashMap<String, String> {
    candidates
        .into_iter()
        .max_by_key(|(lang, _)| {
            if lang.starts_with("zh-hans") || lang == "zh-cn" || lang == "zh" {
                4
            } else if lang.starts_with("zh") {
                3
            } else if lang.starts_with("en") {
                2
            } else {
                1
            }
        })
        .map(|(_, m)| m)
        .unwrap_or_default()
}

fn is_ttml_duet_agent(
    agent: Option<&str>,
    meta: &TtmlHeadMetadata,
    observed_agents: &[String],
) -> bool {
    let Some(a) = agent.filter(|s| !s.trim().is_empty()) else {
        return false;
    };
    if meta.other_agent_ids.contains(a) {
        return false;
    }
    if !meta.duet_agent_ids.is_empty() {
        return meta.duet_agent_ids.contains(a);
    }
    if let Some(primary) = meta.primary_agent_id.as_deref() {
        return a != primary;
    }
    let Some(first) = observed_agents.first() else {
        return false;
    };
    a != first.as_str() && a != "v1"
}

fn parse_ttml_container(element: Node, allow_background: bool) -> TtmlContentResult {
    let mut words: Vec<LyricWord> = Vec::new();
    let mut plain_builder = String::new();
    let mut translation: Option<String> = None;
    let mut translation_lang_score = -1i32;
    let mut romaji: Option<String> = None;
    let mut background_line: Option<LyricLine> = None;

    for node in element.children() {
        if node.is_text() {
            let raw = node.text().unwrap_or("");
            if raw.is_empty() {
                continue;
            }
            let is_pretty_indent =
                raw.trim().is_empty() && (raw.contains('\n') || raw.contains('\r'));
            if is_pretty_indent {
                continue;
            }
            if raw.trim().is_empty() {
                if let Some(last) = words.last_mut() {
                    if !last.text.ends_with(' ') {
                        last.text.push(' ');
                    }
                }
                if !plain_builder.is_empty() && !plain_builder.ends_with(' ') {
                    plain_builder.push(' ');
                }
            } else {
                let cleaned = re_ws_newlines().replace_all(raw, " ");
                plain_builder.push_str(&cleaned);
                if let Some(last) = words.last_mut() {
                    last.text.push_str(&cleaned);
                }
            }
        } else if node.is_element() {
            let tag = node.tag_name().name().to_ascii_lowercase();
            if tag == "br" {
                if let Some(last) = words.last_mut() {
                    if !last.text.ends_with(' ') {
                        last.text.push(' ');
                    }
                }
                if !plain_builder.is_empty() && !plain_builder.ends_with(' ') {
                    plain_builder.push(' ');
                }
                continue;
            }
            if tag != "span" {
                continue;
            }
            let role = get_attr(node, "role")
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            match role.as_str() {
                "x-translation" => {
                    let txt = extract_flattened_node_text(node).trim().to_string();
                    if !txt.is_empty() {
                        let lang = get_attr(node, "lang").unwrap_or("").to_ascii_lowercase();
                        let score =
                            if lang.starts_with("zh-hans") || lang == "zh-cn" || lang == "zh" {
                                4
                            } else if lang.starts_with("zh") {
                                3
                            } else if lang.is_empty() {
                                2
                            } else {
                                1
                            };
                        if score > translation_lang_score {
                            translation = Some(txt);
                            translation_lang_score = score;
                        }
                    }
                }
                "x-roman" => {
                    let txt = extract_flattened_node_text(node).trim().to_string();
                    if !txt.is_empty() && romaji.is_none() {
                        romaji = Some(txt);
                    }
                }
                "x-bg" => {
                    if allow_background {
                        let bg_parsed = parse_ttml_container(node, false);
                        let bg_words = normalize_words(bg_parsed.words);
                        let bg_text = if !bg_words.is_empty() {
                            bg_words
                                .iter()
                                .map(|w| w.text.as_str())
                                .collect::<String>()
                                .trim()
                                .to_string()
                        } else {
                            bg_parsed.plain_text.trim().to_string()
                        };
                        if !bg_text.is_empty() {
                            let bg_start = parse_ttml_time_ms(get_attr(node, "begin"))
                                .or_else(|| bg_words.first().map(|w| w.start_ms))
                                .unwrap_or(-1);
                            let bg_end = parse_ttml_time_ms(get_attr(node, "end"))
                                .or_else(|| {
                                    bg_words.iter().map(|w| w.start_ms + w.duration_ms).max()
                                })
                                .unwrap_or(bg_start.max(0) + 2000);
                            background_line = Some(LyricLine {
                                start_ms: bg_start,
                                end_ms: bg_end,
                                text: bg_text.clone(),
                                translation: bg_parsed.translation.filter(|t| *t != bg_text),
                                romaji: bg_parsed.romaji.filter(|r| *r != bg_text),
                                words: bg_words,
                                is_duet: false,
                                is_background: true,
                                background_line: None,
                            });
                        }
                    }
                }
                _ => {
                    let w_begin = parse_ttml_time_ms(get_attr(node, "begin"));
                    let w_end = parse_ttml_time_ms(get_attr(node, "end"));
                    let w_dur = parse_ttml_time_ms(get_attr(node, "dur"));
                    if let Some(wb) = w_begin {
                        let word_text = extract_flattened_node_text(node);
                        if !word_text.is_empty() {
                            let duration_ms = if let Some(we) = w_end {
                                (we - wb).max(1)
                            } else if let Some(wd) = w_dur {
                                wd.max(1)
                            } else {
                                250
                            };
                            let leading_untimed = if words.is_empty() && !plain_builder.is_empty() {
                                plain_builder.trim_start().to_string()
                            } else {
                                String::new()
                            };
                            words.push(LyricWord {
                                start_ms: wb.max(0),
                                duration_ms,
                                text: format!("{leading_untimed}{word_text}"),
                            });
                            plain_builder.push_str(&word_text);
                        }
                    } else {
                        let nested = parse_ttml_container(node, allow_background);
                        words.extend(nested.words);
                        if !nested.plain_text.is_empty() {
                            plain_builder.push_str(&nested.plain_text);
                        }
                        if translation.is_none() {
                            translation = nested.translation;
                        }
                        if romaji.is_none() {
                            romaji = nested.romaji;
                        }
                        if background_line.is_none() {
                            background_line = nested.background_line;
                        }
                    }
                }
            }
        }
    }

    TtmlContentResult {
        words,
        plain_text: plain_builder,
        translation,
        romaji,
        background_line,
    }
}

fn extract_flattened_node_text(element: Node) -> String {
    let mut sb = String::new();
    for node in element.children() {
        if node.is_text() {
            let raw = node.text().unwrap_or("");
            if raw.trim().is_empty() && (raw.contains('\n') || raw.contains('\r')) {
                continue;
            }
            sb.push_str(&re_ws_newlines().replace_all(raw, " "));
        } else if node.is_element() {
            let role = get_attr(node, "role")
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            if role == "x-translation" || role == "x-roman" || role == "x-bg" {
                continue;
            }
            if node.tag_name().name().eq_ignore_ascii_case("br") {
                if !sb.is_empty() && !sb.ends_with(' ') {
                    sb.push(' ');
                }
            } else {
                sb.push_str(&extract_flattened_node_text(node));
            }
        }
    }
    sb
}

pub fn parse_ttml_time_ms(raw: Option<&str>) -> Option<i64> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(cap) = re_ttml_hms().captures(trimmed) {
        let h = cap[1].parse::<i64>().ok()?;
        let m = cap[2].parse::<i64>().ok()?;
        let s = cap[3].parse::<i64>().ok()?;
        let frac = parse_fraction_to_ms(cap.get(4).map(|x| x.as_str()).unwrap_or(""));
        return Some(h * 3_600_000 + m * 60_000 + s * 1000 + frac);
    }
    if let Some(cap) = re_ttml_ms().captures(trimmed) {
        let m = cap[1].parse::<i64>().ok()?;
        let s = cap[2].parse::<i64>().ok()?;
        let frac = parse_fraction_to_ms(cap.get(3).map(|x| x.as_str()).unwrap_or(""));
        return Some(m * 60_000 + s * 1000 + frac);
    }
    if let Some(cap) = re_ttml_offset().captures(trimmed) {
        let value = cap[1].replace(',', ".").parse::<f64>().ok()?;
        let unit = cap
            .get(2)
            .map(|x| x.as_str().to_ascii_lowercase())
            .unwrap_or_default();
        let ms = match unit.as_str() {
            "ms" => value as i64,
            "m" => (value * 60_000.0) as i64,
            "h" => (value * 3_600_000.0) as i64,
            _ => (value * 1000.0) as i64,
        };
        return Some(ms.max(0));
    }
    None
}

fn parse_fraction_to_ms(frac_raw: &str) -> i64 {
    match frac_raw.len() {
        0 => 0,
        1 => frac_raw.parse::<i64>().unwrap_or(0) * 100,
        2 => frac_raw.parse::<i64>().unwrap_or(0) * 10,
        _ => frac_raw[..3].parse::<i64>().unwrap_or(0),
    }
}

fn finalize_word_parsed_lines(
    track_id: &str,
    mut lines: Vec<LyricLine>,
    initial_credits: Vec<String>,
    extra_lrc_text: &str,
    source_type: LyricSourceType,
    format_label: &str,
) -> ParsedLyrics {
    if lines.is_empty() {
        return ParsedLyrics::empty(track_id, source_type, Some(format_label));
    }
    let text_refs: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
    if is_pure_music_text_list(&text_refs) {
        let mut pure = ParsedLyrics::empty(track_id, source_type, Some(format_label));
        pure.is_pure_music = true;
        pure.credits = initial_credits;
        return pure;
    }

    lines.sort_by_key(|l| l.start_ms);
    let (clean_lines, credits) = separate_leading_credits(lines, initial_credits);
    let mut merged = if !extra_lrc_text.trim().is_empty() {
        merge_inline_extra_lrc(clean_lines, extra_lrc_text, 450)
    } else {
        clean_lines
    };
    normalize_secondary_tracks(&mut merged);

    let has_word_timing = merged.iter().any(|l| {
        !l.words.is_empty()
            || l.background_line
                .as_ref()
                .is_some_and(|bg| !bg.words.is_empty())
    });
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
        track_id: track_id.to_string(),
        source_type,
        lines: merged,
        is_synced: true,
        is_pure_music: false,
        has_word_timing,
        has_translation,
        has_romaji,
        credits,
        matched_song_id: None,
        format_label: Some(format_label.to_string()),
    }
}

fn get_attr<'a>(node: Node<'a, 'a>, local_name: &str) -> Option<&'a str> {
    node.attributes()
        .find(|a| a.name().eq_ignore_ascii_case(local_name))
        .map(|a| a.value())
}

fn find_elements_by_local_name<'a>(root: Node<'a, 'a>, target: &str) -> Vec<Node<'a, 'a>> {
    root.descendants()
        .filter(|n| n.is_element() && n.tag_name().name().eq_ignore_ascii_case(target))
        .collect()
}

fn decode_xml_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }
    let replaced = re_xml_num_entity().replace_all(input, |caps: &regex::Captures| {
        let body = &caps[1];
        let cp = if let Some(hex) = body.strip_prefix('x').or_else(|| body.strip_prefix('X')) {
            u32::from_str_radix(hex, 16).ok()
        } else {
            body.parse::<u32>().ok()
        };
        cp.and_then(char::from_u32)
            .map(|c| c.to_string())
            .unwrap_or_else(|| caps[0].to_string())
    });
    replaced
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}
