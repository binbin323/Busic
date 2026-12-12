//! Heuristic whole-track & per-line classifier distinguishing phonetic/romanized
//! secondary lyrics (Japanese Romaji / Kana furigana, Korean Romanization, Mandarin Pinyin,
//! Cantonese Jyutping, Hokkien Tâi-lô, Bopomofo) from semantic translations.

use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecondaryKind {
    Translation,
    Romaji,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SecondaryVerdict {
    pub kind: SecondaryKind,
    /// True when the evidence is strong enough to override an explicit upstream label
    /// (e.g., NetEase `tlyric` or QQ `trans` containing Romaji/Pinyin/Kana).
    pub high_confidence: bool,
    /// Signed score in `[-1.0, +1.0]`: positive favors Romaji/phonetic, negative favors Translation.
    pub romaji_score: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScriptProfile {
    Japanese,
    Korean,
    Chinese,
    Latin,
    Other,
}

#[derive(Default, Clone, Copy)]
struct ScriptCounts {
    hanzi: usize,
    kana: usize,
    hangul: usize,
    bopomofo: usize,
    latin: usize,
    pinyin_tone_vowels: usize,
    macron_vowels: usize,
    other_alpha: usize,
}

impl ScriptCounts {
    fn from_str(s: &str) -> Self {
        let mut c = Self::default();
        for ch in s.chars() {
            if is_kana(ch) {
                c.kana += 1;
            } else if is_hangul(ch) {
                c.hangul += 1;
            } else if is_bopomofo(ch) {
                c.bopomofo += 1;
            } else if is_hanzi(ch) {
                c.hanzi += 1;
            } else if is_pinyin_tone_vowel(ch) {
                c.latin += 1;
                c.pinyin_tone_vowels += 1;
                if matches!(
                    ch,
                    'ā' | 'ī' | 'ū' | 'ē' | 'ō' | 'Ā' | 'Ī' | 'Ū' | 'Ē' | 'Ō'
                ) {
                    c.macron_vowels += 1;
                }
            } else if ch.is_ascii_alphabetic() || is_latin_extended(ch) {
                c.latin += 1;
            } else if ch.is_alphabetic() {
                c.other_alpha += 1;
            }
        }
        c
    }

    fn add(&mut self, other: Self) {
        self.hanzi += other.hanzi;
        self.kana += other.kana;
        self.hangul += other.hangul;
        self.bopomofo += other.bopomofo;
        self.latin += other.latin;
        self.pinyin_tone_vowels += other.pinyin_tone_vowels;
        self.macron_vowels += other.macron_vowels;
        self.other_alpha += other.other_alpha;
    }

    fn total_letters(&self) -> usize {
        self.hanzi + self.kana + self.hangul + self.bopomofo + self.latin + self.other_alpha
    }

    fn dominant_profile(&self) -> ScriptProfile {
        let total = self.total_letters().max(1);
        // Any meaningful Japanese Kana alongside Hanzi or alone indicates Japanese lyrics
        if self.kana >= 2
            && (self.kana * 10 >= total || self.kana >= self.hangul)
            && self.kana * 4 >= self.hangul
        {
            return ScriptProfile::Japanese;
        }
        if self.hangul >= 2 && self.hangul * 4 >= total {
            return ScriptProfile::Korean;
        }
        if self.hanzi >= 2 && self.hanzi * 3 >= total {
            return ScriptProfile::Chinese;
        }
        if self.latin >= 2 && self.latin * 2 >= total {
            return ScriptProfile::Latin;
        }
        if self.kana > 0 {
            ScriptProfile::Japanese
        } else if self.hangul > 0 {
            ScriptProfile::Korean
        } else if self.hanzi > 0 {
            ScriptProfile::Chinese
        } else if self.latin > 0 {
            ScriptProfile::Latin
        } else {
            ScriptProfile::Other
        }
    }
}

/// Classifies a secondary lyric track (paired with its corresponding primary lines)
/// as either `SecondaryKind::Romaji` (phonetic guide / romanization / furigana / pinyin / jyutping)
/// or `SecondaryKind::Translation` (semantic translation).
pub fn classify_secondary_track(pairs: &[(&str, &str)]) -> SecondaryVerdict {
    if pairs.is_empty() {
        return SecondaryVerdict {
            kind: SecondaryKind::Translation,
            high_confidence: false,
            romaji_score: -0.5,
        };
    }

    let mut pri_counts = ScriptCounts::default();
    let mut sec_counts = ScriptCounts::default();

    let mut sec_tokens: Vec<String> = Vec::new();
    let mut tone_digit_tokens = 0usize;
    let mut contraction_tokens = 0usize;
    let mut total_pri_hanzi_on_latin_lines = 0usize;
    let mut total_sec_latin_words_on_hanzi_lines = 0usize;
    let mut hanzi_latin_line_pairs = 0usize;

    for &(pri, sec) in pairs {
        let pt = pri.trim();
        let st = sec.trim();
        if st.is_empty() {
            continue;
        }
        let pc = ScriptCounts::from_str(pt);
        let sc = ScriptCounts::from_str(st);
        pri_counts.add(pc);
        sec_counts.add(sc);

        // Exclude Latin words already appearing verbatim in the primary line
        // so English loanwords in J-pop / K-pop ("Love", "Baby", "Tonight") never bias detection.
        let pri_latin_words: HashSet<String> = extract_latin_tokens(pt)
            .into_iter()
            .map(|(w, _, _)| w)
            .collect();

        let line_sec_tokens = extract_latin_tokens(st);
        let mut line_non_shared_latin = 0usize;
        for (tok, has_tone_digit, has_contraction) in line_sec_tokens {
            if pri_latin_words.contains(&tok) {
                continue;
            }
            if has_tone_digit {
                tone_digit_tokens += 1;
            }
            if has_contraction {
                contraction_tokens += 1;
            }
            sec_tokens.push(tok);
            line_non_shared_latin += 1;
        }

        if pc.hanzi >= 2
            && pc.kana == 0
            && pc.hangul == 0
            && line_non_shared_latin >= 2
            && sc.hanzi == 0
        {
            total_pri_hanzi_on_latin_lines += pc.hanzi;
            total_sec_latin_words_on_hanzi_lines += line_non_shared_latin;
            hanzi_latin_line_pairs += 1;
        }
    }

    let sec_total = sec_counts.total_letters();
    if sec_total == 0 {
        return SecondaryVerdict {
            kind: SecondaryKind::Translation,
            high_confidence: false,
            romaji_score: -0.2,
        };
    }

    let pri_profile = pri_counts.dominant_profile();

    // 1. Bopomofo / Zhuyin secondary -> unmistakably phonetic
    if sec_counts.bopomofo >= 2 && sec_counts.bopomofo * 3 >= sec_total {
        return SecondaryVerdict {
            kind: SecondaryKind::Romaji,
            high_confidence: true,
            romaji_score: 0.98,
        };
    }

    // 2. Japanese Kana-only furigana/reading for Japanese lyrics containing Kanji -> phonetic
    if pri_profile == ScriptProfile::Japanese
        && pri_counts.hanzi >= 1
        && sec_counts.kana >= 3
        && sec_counts.hanzi * 12 <= sec_counts.kana
        && sec_counts.latin * 4 <= sec_counts.kana
    {
        return SecondaryVerdict {
            kind: SecondaryKind::Romaji,
            high_confidence: true,
            romaji_score: 0.96,
        };
    }

    // 3. Secondary is predominantly Chinese Hanzi (no Kana) -> semantic Translation
    //    (covers Japanese->ZH, Korean->ZH, English->ZH, Hokkien/Cantonese->Mandarin)
    if sec_counts.hanzi >= 2
        && sec_counts.hanzi * 2 >= sec_total
        && sec_counts.kana * 6 <= sec_counts.hanzi
    {
        return SecondaryVerdict {
            kind: SecondaryKind::Translation,
            high_confidence: true,
            romaji_score: -0.95,
        };
    }

    // 4. Secondary is predominantly Korean Hangul -> semantic Translation
    if sec_counts.hangul >= 2 && sec_counts.hangul * 2 >= sec_total {
        return SecondaryVerdict {
            kind: SecondaryKind::Translation,
            high_confidence: true,
            romaji_score: -0.95,
        };
    }

    // 5. Secondary is predominantly Japanese (Kanji + Kana) for a non-Japanese song -> Translation
    if pri_profile != ScriptProfile::Japanese
        && sec_counts.kana >= 2
        && (sec_counts.kana + sec_counts.hanzi) * 2 >= sec_total
    {
        return SecondaryVerdict {
            kind: SecondaryKind::Translation,
            high_confidence: true,
            romaji_score: -0.92,
        };
    }

    // 6. Secondary is predominantly Latin script -> distinguish Romanization vs Translation (English/etc.)
    if sec_counts.latin * 2 >= sec_total && !sec_tokens.is_empty() {
        // Explicit tone-marked Pinyin (with non-macron tones áǎà éěè íǐì óǒò úǔù ǖǘǚǜ) or tone digits (ngo5 dei6)
        let non_macron_pinyin_tones = sec_counts
            .pinyin_tone_vowels
            .saturating_sub(sec_counts.macron_vowels);

        match pri_profile {
            ScriptProfile::Japanese => {
                return score_japanese_romaji_vs_english(
                    &sec_tokens,
                    sec_counts.macron_vowels,
                    contraction_tokens,
                );
            }
            ScriptProfile::Korean => {
                return score_korean_roman_vs_english(&sec_tokens, contraction_tokens);
            }
            ScriptProfile::Chinese => {
                return score_chinese_phonetic_vs_english(
                    &sec_tokens,
                    non_macron_pinyin_tones,
                    sec_counts.pinyin_tone_vowels,
                    tone_digit_tokens,
                    contraction_tokens,
                    hanzi_latin_line_pairs,
                    total_pri_hanzi_on_latin_lines,
                    total_sec_latin_words_on_hanzi_lines,
                );
            }
            ScriptProfile::Latin => {
                // Both primary and secondary are Latin (e.g., English <-> Spanish/French) -> Translation
                return SecondaryVerdict {
                    kind: SecondaryKind::Translation,
                    high_confidence: false,
                    romaji_score: -0.60,
                };
            }
            ScriptProfile::Other => {
                // Non-CJK non-Latin primary (e.g., Russian, Thai, Arabic) with Latin secondary
                let eng_ratio = english_stopword_ratio(&sec_tokens, contraction_tokens);
                if eng_ratio >= 0.20 {
                    return SecondaryVerdict {
                        kind: SecondaryKind::Translation,
                        high_confidence: true,
                        romaji_score: -0.75,
                    };
                }
                return SecondaryVerdict {
                    kind: SecondaryKind::Romaji,
                    high_confidence: false,
                    romaji_score: 0.25,
                };
            }
        }
    }

    SecondaryVerdict {
        kind: SecondaryKind::Translation,
        high_confidence: false,
        romaji_score: -0.3,
    }
}

/// Normalizes `translation` and `romaji` fields across an already-parsed lyric list:
/// - If only `translation` exists and whole-track analysis strongly detects Romaji/phonetic -> moves to `romaji`.
/// - If only `romaji` exists and whole-track analysis strongly detects Translation -> moves to `translation`.
/// - If both exist and are strongly inverted -> swaps them.
pub fn normalize_secondary_tracks(lines: &mut [crate::model::LyricLine]) {
    if lines.is_empty() {
        return;
    }
    let trans_pairs: Vec<(&str, &str)> = lines
        .iter()
        .filter_map(|l| {
            l.translation
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|tr| (l.text.as_str(), tr))
        })
        .collect();
    let roma_pairs: Vec<(&str, &str)> = lines
        .iter()
        .filter_map(|l| {
            l.romaji
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|ro| (l.text.as_str(), ro))
        })
        .collect();

    let has_trans = !trans_pairs.is_empty();
    let has_roma = !roma_pairs.is_empty();

    let action = match (has_trans, has_roma) {
        (true, false) => {
            let v = classify_secondary_track(&trans_pairs);
            if v.kind == SecondaryKind::Romaji && v.high_confidence {
                1 // move translation -> romaji
            } else {
                0
            }
        }
        (false, true) => {
            let v = classify_secondary_track(&roma_pairs);
            if v.kind == SecondaryKind::Translation && v.high_confidence {
                2 // move romaji -> translation
            } else {
                0
            }
        }
        (true, true) => {
            let vt = classify_secondary_track(&trans_pairs);
            let vr = classify_secondary_track(&roma_pairs);
            if vt.kind == SecondaryKind::Romaji
                && vt.high_confidence
                && vr.kind == SecondaryKind::Translation
                && vr.high_confidence
            {
                3 // swap
            } else {
                0
            }
        }
        (false, false) => 0,
    };

    match action {
        1 => {
            for line in lines.iter_mut() {
                if line.romaji.is_none() {
                    line.romaji = line.translation.take();
                }
                if let Some(bg) = line.background_line.as_deref_mut() {
                    if bg.romaji.is_none() {
                        bg.romaji = bg.translation.take();
                    }
                }
            }
        }
        2 => {
            for line in lines.iter_mut() {
                if line.translation.is_none() {
                    line.translation = line.romaji.take();
                }
                if let Some(bg) = line.background_line.as_deref_mut() {
                    if bg.translation.is_none() {
                        bg.translation = bg.romaji.take();
                    }
                }
            }
        }
        3 => {
            for line in lines.iter_mut() {
                std::mem::swap(&mut line.translation, &mut line.romaji);
                if let Some(bg) = line.background_line.as_deref_mut() {
                    std::mem::swap(&mut bg.translation, &mut bg.romaji);
                }
            }
        }
        _ => {}
    }
}

// ===== Language-specific Latin romanization vs English scoring =====

fn score_japanese_romaji_vs_english(
    tokens: &[String],
    macron_vowels: usize,
    contraction_tokens: usize,
) -> SecondaryVerdict {
    let n = tokens.len().max(1) as f32;
    let mora_ok = tokens
        .iter()
        .filter(|t| is_valid_japanese_romaji_token(t))
        .count() as f32;
    let mora_ratio = mora_ok / n;

    let jp_marker_hits = tokens
        .iter()
        .filter(|t| is_japanese_romaji_marker(t))
        .count() as f32;
    let jp_marker_ratio = jp_marker_hits / n;

    let eng_stop = tokens.iter().filter(|t| is_english_stopword(t)).count() as f32;
    let eng_ratio = (eng_stop + contraction_tokens as f32 * 1.5) / n;

    let non_jp_letters = tokens
        .iter()
        .filter(|t| {
            t.bytes().any(|b| matches!(b, b'l' | b'v' | b'q' | b'x'))
                || t.contains("th")
                || t.contains("wh")
                || t.contains("gh")
                || t.contains("ck")
        })
        .count() as f32
        / n;

    let mut score = (mora_ratio - 0.55) * 1.45
        + jp_marker_ratio * 0.90
        + if macron_vowels > 0 { 0.30 } else { 0.0 }
        - eng_ratio * 1.65
        - non_jp_letters * 1.15;
    score = score.clamp(-1.0, 1.0);

    if (mora_ratio >= 0.78 && eng_ratio <= 0.14 && non_jp_letters <= 0.12)
        || (mora_ratio >= 0.68 && jp_marker_ratio >= 0.18 && eng_ratio <= 0.12)
        || (macron_vowels >= 2 && mora_ratio >= 0.65 && eng_ratio <= 0.15)
    {
        return SecondaryVerdict {
            kind: SecondaryKind::Romaji,
            high_confidence: tokens.len() >= 3 || macron_vowels > 0,
            romaji_score: score.max(0.55),
        };
    }

    if eng_ratio >= 0.18 || (mora_ratio < 0.48 && non_jp_letters >= 0.15) {
        return SecondaryVerdict {
            kind: SecondaryKind::Translation,
            high_confidence: true,
            romaji_score: score.min(-0.55),
        };
    }

    SecondaryVerdict {
        kind: if score >= 0.08 {
            SecondaryKind::Romaji
        } else {
            SecondaryKind::Translation
        },
        high_confidence: false,
        romaji_score: score,
    }
}

fn score_korean_roman_vs_english(tokens: &[String], contraction_tokens: usize) -> SecondaryVerdict {
    let n = tokens.len().max(1) as f32;
    let kr_ok = tokens
        .iter()
        .filter(|t| is_valid_korean_roman_token(t))
        .count() as f32;
    let kr_ratio = kr_ok / n;

    let kr_signature = tokens
        .iter()
        .filter(|t| has_korean_roman_signature(t))
        .count() as f32;
    let kr_sig_ratio = kr_signature / n;

    let eng_stop = tokens.iter().filter(|t| is_english_stopword(t)).count() as f32;
    let eng_ratio = (eng_stop + contraction_tokens as f32 * 1.5) / n;

    let non_kr_letters = tokens
        .iter()
        .filter(|t| {
            t.bytes()
                .any(|b| matches!(b, b'f' | b'v' | b'q' | b'x' | b'z'))
                || t.contains("th")
                || t.contains("wh")
                || t.contains("gh")
                || t.contains("ph")
        })
        .count() as f32
        / n;

    let score =
        ((kr_ratio - 0.55) * 1.25 + kr_sig_ratio * 1.35 - eng_ratio * 1.85 - non_kr_letters * 1.30)
            .clamp(-1.0, 1.0);

    if (kr_ratio >= 0.78 && kr_sig_ratio >= 0.22 && eng_ratio <= 0.10 && non_kr_letters <= 0.08)
        || (kr_ratio >= 0.85 && kr_signature >= 2.0 && eng_ratio <= 0.08)
    {
        return SecondaryVerdict {
            kind: SecondaryKind::Romaji,
            high_confidence: tokens.len() >= 2,
            romaji_score: score.max(0.55),
        };
    }

    if eng_ratio >= 0.16 || non_kr_letters >= 0.15 || kr_ratio < 0.50 {
        return SecondaryVerdict {
            kind: SecondaryKind::Translation,
            high_confidence: true,
            romaji_score: score.min(-0.55),
        };
    }

    SecondaryVerdict {
        kind: if score >= 0.12 {
            SecondaryKind::Romaji
        } else {
            SecondaryKind::Translation
        },
        high_confidence: false,
        romaji_score: score,
    }
}

#[allow(clippy::too_many_arguments)]
fn score_chinese_phonetic_vs_english(
    tokens: &[String],
    non_macron_pinyin_tones: usize,
    total_pinyin_tones: usize,
    tone_digit_tokens: usize,
    contraction_tokens: usize,
    hanzi_latin_line_pairs: usize,
    total_pri_hanzi: usize,
    total_sec_words: usize,
) -> SecondaryVerdict {
    let n = tokens.len().max(1) as f32;
    let tone_digit_ratio = tone_digit_tokens as f32 / n;

    // 1. Explicit tone-marked Pinyin (wǒ ài nǐ) or tone-digit Jyutping/Pinyin/Tâi-lô (ngo5 dei6 jat1 hei2)
    if non_macron_pinyin_tones >= 2
        || total_pinyin_tones >= 3
        || (tone_digit_tokens >= 2 && tone_digit_ratio >= 0.35)
    {
        return SecondaryVerdict {
            kind: SecondaryKind::Romaji,
            high_confidence: true,
            romaji_score: 0.95,
        };
    }

    let pinyin_ok = tokens.iter().filter(|t| is_valid_pinyin_word(t)).count() as f32;
    let pinyin_ratio = pinyin_ok / n;

    let jyut_ok = tokens
        .iter()
        .filter(|t| is_valid_jyutping_syllable(t))
        .count() as f32;
    let jyut_ratio = jyut_ok / n;

    let best_phonetic_ratio = pinyin_ratio.max(jyut_ratio);

    let eng_stop = tokens.iter().filter(|t| is_english_stopword(t)).count() as f32;
    let eng_ratio = (eng_stop + contraction_tokens as f32 * 1.5) / n;

    // Check syllable-to-Hanzi count alignment (Pinyin/Jyutping usually has ~1 Latin word per Hanzi)
    let count_ratio_ok = if hanzi_latin_line_pairs > 0 && total_pri_hanzi >= 2 {
        let ratio = total_sec_words as f32 / total_pri_hanzi as f32;
        (0.75..=1.35).contains(&ratio)
    } else {
        false
    };

    // High-confidence untoned Pinyin (e.g. "wo dui ni xiang lai xiang qu" / "xing kong")
    // Require strong syllable validity + very low English stopword count
    if pinyin_ratio >= 0.85
        && eng_ratio <= 0.10
        && (tokens.len() >= 2 && (count_ratio_ok || tokens.len() >= 4))
    {
        return SecondaryVerdict {
            kind: SecondaryKind::Romaji,
            high_confidence: true,
            romaji_score: 0.85,
        };
    }

    // High-confidence untoned Cantonese Jyutping (e.g. "hei fun nei" / "ngo dei jat hei")
    if jyut_ratio >= 0.85 && eng_ratio <= 0.08 && count_ratio_ok && tokens.len() >= 3 {
        return SecondaryVerdict {
            kind: SecondaryKind::Romaji,
            high_confidence: true,
            romaji_score: 0.80,
        };
    }

    let score = ((best_phonetic_ratio - 0.65) * 1.35 + if count_ratio_ok { 0.22 } else { -0.15 }
        - eng_ratio * 2.0)
        .clamp(-1.0, 1.0);

    if eng_ratio >= 0.14 || best_phonetic_ratio < 0.55 {
        return SecondaryVerdict {
            kind: SecondaryKind::Translation,
            high_confidence: true,
            romaji_score: score.min(-0.60),
        };
    }

    SecondaryVerdict {
        kind: if score >= 0.18 {
            SecondaryKind::Romaji
        } else {
            SecondaryKind::Translation
        },
        high_confidence: false,
        romaji_score: score,
    }
}

fn english_stopword_ratio(tokens: &[String], contraction_tokens: usize) -> f32 {
    let n = tokens.len().max(1) as f32;
    let eng_stop = tokens.iter().filter(|t| is_english_stopword(t)).count() as f32;
    (eng_stop + contraction_tokens as f32 * 1.5) / n
}

// ===== Tokenization & Unicode Script Helpers =====

/// Extracts lowercase normalized Latin words along with `(has_trailing_tone_digit, has_english_contraction)`.
fn extract_latin_tokens(text: &str) -> Vec<(String, bool, bool)> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut has_digit = false;
    let mut has_contraction = false;

    let chars: Vec<char> = text.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch.is_ascii_alphabetic() || is_pinyin_tone_vowel(ch) || is_latin_extended(ch) {
            cur.push(normalize_latin_char(ch));
        } else if ch.is_ascii_digit() && !cur.is_empty() && matches!(ch, '1'..='9') {
            // Jyutping / Pinyin / Tâi-lô tone number attached directly to a syllable (e.g., "ngo5", "jyu4")
            let next_is_letter = chars
                .get(i + 1)
                .is_some_and(|n| n.is_ascii_alphabetic() || is_latin_extended(*n));
            if !next_is_letter {
                has_digit = true;
            }
        } else if (ch == '\'' || ch == '’') && !cur.is_empty() {
            // Check English contractions like don't, I'm, you're, it's, we've, can't
            let tail: String = chars[i + 1..]
                .iter()
                .take_while(|c| c.is_ascii_alphabetic())
                .map(|c| c.to_ascii_lowercase())
                .collect();
            if matches!(tail.as_str(), "s" | "t" | "m" | "re" | "ve" | "ll" | "d") {
                has_contraction = true;
                cur.push('\'');
            }
        } else if !cur.is_empty() {
            out.push((std::mem::take(&mut cur), has_digit, has_contraction));
            has_digit = false;
            has_contraction = false;
        }
        i += 1;
    }
    if !cur.is_empty() {
        out.push((cur, has_digit, has_contraction));
    }
    out
}

fn normalize_latin_char(ch: char) -> char {
    match ch {
        'ā' | 'á' | 'ǎ' | 'à' | 'â' | 'ä' | 'Ā' | 'Á' | 'Ǎ' | 'À' | 'Â' | 'Ä' => 'a',
        'ē' | 'é' | 'ě' | 'è' | 'ê' | 'ë' | 'Ē' | 'É' | 'Ě' | 'È' | 'Ê' | 'Ë' => 'e',
        'ī' | 'í' | 'ǐ' | 'ì' | 'î' | 'ï' | 'Ī' | 'Í' | 'Ǐ' | 'Ì' | 'Î' | 'Ï' => 'i',
        'ō' | 'ó' | 'ǒ' | 'ò' | 'ô' | 'ö' | 'Ō' | 'Ó' | 'Ǒ' | 'Ò' | 'Ô' | 'Ö' => 'o',
        'ū' | 'ú' | 'ǔ' | 'ù' | 'û' | 'Ū' | 'Ú' | 'Ǔ' | 'Ù' | 'Û' => 'u',
        'ǖ' | 'ǘ' | 'ǚ' | 'ǜ' | 'ü' | 'Ǖ' | 'Ǘ' | 'Ǚ' | 'Ǜ' | 'Ü' => 'v',
        _ => ch.to_ascii_lowercase(),
    }
}

fn is_hanzi(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2A6DF
    )
}

fn is_kana(ch: char) -> bool {
    matches!(ch as u32, 0x3040..=0x309F | 0x30A0..=0x30FF | 0x31F0..=0x31FF)
}

fn is_hangul(ch: char) -> bool {
    matches!(ch as u32, 0xAC00..=0xD7AF | 0x1100..=0x11FF | 0x3130..=0x318F)
}

fn is_bopomofo(ch: char) -> bool {
    matches!(ch as u32, 0x3105..=0x312F | 0x31A0..=0x31BF)
}

fn is_pinyin_tone_vowel(ch: char) -> bool {
    matches!(
        ch,
        'ā' | 'á'
            | 'ǎ'
            | 'à'
            | 'ē'
            | 'é'
            | 'ě'
            | 'è'
            | 'ī'
            | 'í'
            | 'ǐ'
            | 'ì'
            | 'ō'
            | 'ó'
            | 'ǒ'
            | 'ò'
            | 'ū'
            | 'ú'
            | 'ǔ'
            | 'ù'
            | 'ǖ'
            | 'ǘ'
            | 'ǚ'
            | 'ǜ'
            | 'Ā'
            | 'Á'
            | 'Ǎ'
            | 'À'
            | 'Ē'
            | 'É'
            | 'Ě'
            | 'È'
            | 'Ī'
            | 'Í'
            | 'Ǐ'
            | 'Ì'
            | 'Ō'
            | 'Ó'
            | 'Ǒ'
            | 'Ò'
            | 'Ū'
            | 'Ú'
            | 'Ǔ'
            | 'Ù'
            | 'Ǖ'
            | 'Ǘ'
            | 'Ǚ'
            | 'Ǜ'
    )
}

fn is_latin_extended(ch: char) -> bool {
    matches!(ch as u32, 0x00C0..=0x024F)
}

// ===== Japanese Romaji Mora Segmenter =====

fn is_valid_japanese_romaji_token(raw: &str) -> bool {
    let s = raw.trim_matches('\'');
    if s.is_empty() || s.contains('\'') || !s.is_ascii() {
        return false;
    }
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        let rem = &s[i..];

        // Geminate consonant (sokuon っ): `tch` (matcha, kocchi) or doubled consonant `kk/ss/tt/pp/cc/gg/zz/dd/bb`
        if rem.starts_with("tch") && i + 3 < len {
            i += 1;
            continue;
        }
        if rem.len() >= 3
            && bytes[i] == bytes[i + 1]
            && matches!(
                bytes[i],
                b'k' | b's' | b't' | b'p' | b'c' | b'g' | b'z' | b'd' | b'b' | b'h' | b'f' | b'j'
            )
        {
            i += 1;
            continue;
        }

        // 3-char Hepburn / Kunrei morae
        if rem.len() >= 3 && is_jp_mora3(&rem[..3]) {
            i += 3;
            continue;
        }
        // 2-char morae
        if rem.len() >= 2 && is_jp_mora2(&rem[..2]) {
            i += 2;
            continue;
        }
        // 1-char vowels or syllabic `n` (or `m` before `b/p/m` as in `sempai`/`konbanwa`)
        if matches!(bytes[i], b'a' | b'i' | b'u' | b'e' | b'o' | b'n') {
            i += 1;
            continue;
        }
        if bytes[i] == b'm' && i + 1 < len && matches!(bytes[i + 1], b'b' | b'p' | b'm') {
            i += 1;
            continue;
        }
        return false;
    }
    true
}

fn is_jp_mora3(s: &str) -> bool {
    matches!(
        s,
        "sha"
            | "shi"
            | "shu"
            | "she"
            | "sho"
            | "cha"
            | "chi"
            | "chu"
            | "che"
            | "cho"
            | "tsu"
            | "tsa"
            | "tsi"
            | "tse"
            | "tso"
            | "kya"
            | "kyu"
            | "kyo"
            | "gya"
            | "gyu"
            | "gyo"
            | "nya"
            | "nyu"
            | "nyo"
            | "hya"
            | "hyu"
            | "hyo"
            | "bya"
            | "byu"
            | "byo"
            | "pya"
            | "pyu"
            | "pyo"
            | "mya"
            | "myu"
            | "myo"
            | "rya"
            | "ryu"
            | "ryo"
            | "sya"
            | "syu"
            | "syo"
            | "zya"
            | "zyu"
            | "zyo"
            | "tya"
            | "tyu"
            | "tyo"
            | "dya"
            | "dyu"
            | "dyo"
            | "jya"
            | "jyu"
            | "jyo"
            | "fya"
            | "fyu"
            | "fyo"
            | "dzu"
            | "kwa"
            | "gwa"
    )
}

fn is_jp_mora2(s: &str) -> bool {
    matches!(
        s,
        "ka" | "ki"
            | "ku"
            | "ke"
            | "ko"
            | "ga"
            | "gi"
            | "gu"
            | "ge"
            | "go"
            | "sa"
            | "si"
            | "su"
            | "se"
            | "so"
            | "za"
            | "zi"
            | "zu"
            | "ze"
            | "zo"
            | "ja"
            | "ji"
            | "ju"
            | "je"
            | "jo"
            | "ta"
            | "ti"
            | "tu"
            | "te"
            | "to"
            | "da"
            | "di"
            | "du"
            | "de"
            | "do"
            | "na"
            | "ni"
            | "nu"
            | "ne"
            | "no"
            | "ha"
            | "hi"
            | "hu"
            | "he"
            | "ho"
            | "fa"
            | "fi"
            | "fu"
            | "fe"
            | "fo"
            | "ba"
            | "bi"
            | "bu"
            | "be"
            | "bo"
            | "pa"
            | "pi"
            | "pu"
            | "pe"
            | "po"
            | "ma"
            | "mi"
            | "mu"
            | "me"
            | "mo"
            | "ya"
            | "yu"
            | "ye"
            | "yo"
            | "ra"
            | "ri"
            | "ru"
            | "re"
            | "ro"
            | "wa"
            | "wi"
            | "we"
            | "wo"
    )
}

fn is_japanese_romaji_marker(tok: &str) -> bool {
    matches!(
        tok,
        "wa" | "ga"
            | "wo"
            | "ni"
            | "de"
            | "mo"
            | "kara"
            | "made"
            | "kimi"
            | "boku"
            | "watashi"
            | "anata"
            | "kono"
            | "sono"
            | "ano"
            | "dake"
            | "nara"
            | "naraba"
            | "shite"
            | "kure"
            | "imasu"
            | "desu"
            | "nai"
            | "iru"
            | "aru"
            | "koto"
            | "mono"
            | "kokoro"
            | "sekai"
            | "sora"
            | "yoru"
            | "yume"
            | "mirai"
            | "hito"
            | "ima"
            | "mata"
            | "zutto"
            | "kitto"
            | "motto"
            | "dakedo"
            | "dakara"
            | "soshite"
            | "sore"
            | "kore"
            | "nani"
            | "doko"
            | "itsu"
            | "dare"
            | "demo"
            | "kedo"
            | "futari"
            | "hitori"
            | "namida"
            | "hikari"
            | "kaze"
            | "hana"
            | "ame"
            | "hoshi"
            | "suki"
            | "aishiteru"
            | "arigatou"
            | "sayonara"
            | "yasashii"
            | "kanashii"
            | "sabishii"
            | "tsuyoku"
            | "kakeru"
            | "tokete"
            | "shizumu"
            | "yuku"
            | "iku"
            | "kuru"
            | "miru"
            | "kiku"
            | "omoi"
            | "omou"
            | "wasure"
            | "mitsume"
            | "dakishime"
            | "tewo"
            | "koe"
            | "uta"
    )
}

// ===== Korean Revised Romanization Segmenter =====

fn is_valid_korean_roman_token(raw: &str) -> bool {
    let s = raw.trim_matches('\'');
    if s.is_empty() || s.contains('\'') || !s.is_ascii() || s.len() > 28 {
        return false;
    }
    if s.bytes()
        .any(|b| matches!(b, b'f' | b'v' | b'q' | b'x' | b'z'))
    {
        return false;
    }
    if s.contains("th")
        || s.contains("wh")
        || s.contains("gh")
        || s.contains("ph")
        || s.contains("ck")
    {
        return false;
    }

    const ONSETS: &[&str] = &[
        "kk", "tt", "pp", "ss", "jj", "ch", "g", "n", "d", "r", "l", "m", "b", "s", "j", "k", "t",
        "p", "h", "",
    ];
    const VOWELS: &[&str] = &[
        "yae", "yeo", "wae", "ae", "eo", "ye", "wa", "oe", "yo", "wo", "we", "wi", "yu", "eu",
        "ui", "oo", "ee", "a", "e", "o", "u", "i",
    ];
    const CODAS: &[&str] = &[
        "ng", "k", "n", "t", "l", "m", "p", "g", "d", "b", "s", "r", "",
    ];

    let n = s.len();
    let mut dp = vec![false; n + 1];
    dp[0] = true;

    for i in 0..n {
        if !dp[i] {
            continue;
        }
        let rem = &s[i..];
        for &on in ONSETS {
            if !rem.starts_with(on) {
                continue;
            }
            let after_on = &rem[on.len()..];
            for &v in VOWELS {
                if !after_on.starts_with(v) {
                    continue;
                }
                let after_v = &after_on[v.len()..];
                for &co in CODAS {
                    if after_v.starts_with(co) {
                        dp[i + on.len() + v.len() + co.len()] = true;
                    }
                }
            }
        }
    }
    dp[n]
}

fn has_korean_roman_signature(tok: &str) -> bool {
    if tok.contains("eo")
        || tok.contains("eu")
        || tok.contains("ae")
        || tok.contains("ui")
        || tok.contains("yeo")
        || tok.contains("kk")
        || tok.contains("jj")
        || tok.contains("tt")
        || tok.contains("pp")
    {
        return true;
    }
    if tok.len() >= 4
        && (tok.ends_with("eul")
            || tok.ends_with("reul")
            || tok.ends_with("neun")
            || tok.ends_with("eun")
            || tok.ends_with("eseo")
            || tok.ends_with("ege")
            || tok.ends_with("hago")
            || tok.ends_with("jiman")
            || tok.ends_with("haeyo")
            || tok.ends_with("haetta")
            || tok.ends_with("sipeo")
            || tok.ends_with("sarang"))
    {
        return true;
    }
    matches!(
        tok,
        "sarang"
            | "saranghae"
            | "geudae"
            | "uri"
            | "uriga"
            | "naega"
            | "niga"
            | "neoreul"
            | "nareul"
            | "bogo"
            | "sipeo"
            | "manna"
            | "maeum"
            | "haneul"
            | "byeol"
            | "saram"
            | "sesang"
            | "sigan"
            | "gieok"
            | "nunmul"
            | "gaseum"
            | "gajima"
            | "hajima"
            | "geurae"
            | "jigeum"
            | "yeongwonhi"
            | "dasi"
            | "hamkke"
            | "honja"
            | "joha"
            | "mianhae"
            | "gomawo"
            | "annyeong"
            | "ireohke"
            | "geureohke"
            | "eodiseo"
    )
}

// ===== Chinese Pinyin & Cantonese Jyutping Segmenters =====

fn is_valid_pinyin_word(raw: &str) -> bool {
    let s = raw.trim_matches('\'');
    if s.is_empty() || s.contains('\'') || !s.is_ascii() || s.len() > 24 {
        return false;
    }
    if is_valid_pinyin_syllable(s) {
        return true;
    }
    // Allow 2..=4 concatenated Pinyin syllables (e.g., "nihao", "xingkong")
    let n = s.len();
    let mut dp = vec![false; n + 1];
    dp[0] = true;
    for i in 0..n {
        if !dp[i] {
            continue;
        }
        let max_end = (i + 6).min(n);
        for end in (i + 1)..=max_end {
            if is_valid_pinyin_syllable(&s[i..end]) {
                dp[end] = true;
            }
        }
    }
    dp[n]
}

fn is_valid_pinyin_syllable(s: &str) -> bool {
    PINYIN_SYLLABLES.binary_search(&s).is_ok()
}

fn is_valid_jyutping_syllable(raw: &str) -> bool {
    let s = raw.trim_matches('\'');
    if s.is_empty() || s.contains('\'') || !s.is_ascii() || s.len() > 8 {
        return false;
    }
    if matches!(s, "m" | "ng") {
        return true;
    }
    const ONSETS: &[&str] = &[
        "ng", "gw", "kw", "ts", "ch", "sh", "b", "p", "m", "f", "d", "t", "n", "l", "g", "k", "h",
        "w", "z", "c", "s", "j", "y", "",
    ];
    const FINALS: &[&str] = &[
        "oeng", "aang", "aai", "aau", "aam", "aan", "aap", "aat", "aak", "oek", "eoi", "eon",
        "eot", "ang", "eng", "ing", "ong", "ung", "yun", "yut", "aa", "ai", "au", "am", "an", "ap",
        "at", "ak", "ei", "eu", "em", "ep", "ek", "iu", "im", "in", "ip", "it", "ik", "oi", "ou",
        "on", "ot", "ok", "oe", "ui", "un", "ut", "uk", "yu", "a", "e", "i", "o", "u",
    ];
    for &on in ONSETS {
        if let Some(rest) = s.strip_prefix(on) {
            if FINALS.contains(&rest) {
                return true;
            }
        }
    }
    false
}

fn is_english_stopword(tok: &str) -> bool {
    matches!(
        tok,
        "the"
            | "and"
            | "that"
            | "this"
            | "with"
            | "for"
            | "from"
            | "have"
            | "has"
            | "had"
            | "are"
            | "was"
            | "were"
            | "been"
            | "being"
            | "will"
            | "would"
            | "could"
            | "should"
            | "what"
            | "when"
            | "where"
            | "which"
            | "who"
            | "why"
            | "how"
            | "your"
            | "yours"
            | "our"
            | "ours"
            | "their"
            | "theirs"
            | "his"
            | "her"
            | "hers"
            | "its"
            | "my"
            | "mine"
            | "not"
            | "but"
            | "just"
            | "like"
            | "love"
            | "heart"
            | "time"
            | "know"
            | "feel"
            | "never"
            | "always"
            | "every"
            | "about"
            | "into"
            | "through"
            | "over"
            | "under"
            | "again"
            | "still"
            | "even"
            | "only"
            | "because"
            | "before"
            | "after"
            | "without"
            | "within"
            | "between"
            | "world"
            | "night"
            | "light"
            | "dream"
            | "dreams"
            | "sky"
            | "star"
            | "stars"
            | "starry"
            | "eyes"
            | "hand"
            | "hands"
            | "away"
            | "here"
            | "there"
            | "come"
            | "back"
            | "want"
            | "need"
            | "make"
            | "take"
            | "give"
            | "keep"
            | "hold"
            | "don't"
            | "can't"
            | "won't"
            | "i'm"
            | "you're"
            | "we're"
            | "they're"
            | "it's"
            | "that's"
            | "there's"
            | "isn't"
            | "aren't"
            | "wasn't"
            | "didn't"
            | "doesn't"
            | "word"
            | "words"
            | "song"
            | "think"
            | "thinking"
            | "miss"
            | "missing"
            | "falling"
            | "melting"
            | "sinking"
            | "alone"
            | "together"
            | "forever"
            | "tonight"
            | "today"
            | "tomorrow"
            | "yesterday"
            | "memory"
            | "memories"
            | "tears"
            | "smile"
            | "voice"
            | "of"
            | "in"
            | "to"
            | "is"
            | "it"
            | "on"
            | "at"
            | "by"
            | "as"
            | "if"
            | "or"
    )
}

/// Complete sorted table of canonical Mandarin Pinyin syllables (with `ü` normalized to `v`).
const PINYIN_SYLLABLES: &[&str] = &[
    "a", "ai", "an", "ang", "ao", "ba", "bai", "ban", "bang", "bao", "bei", "ben", "beng", "bi",
    "bian", "biao", "bie", "bin", "bing", "bo", "bu", "ca", "cai", "can", "cang", "cao", "ce",
    "cen", "ceng", "cha", "chai", "chan", "chang", "chao", "che", "chen", "cheng", "chi", "chong",
    "chou", "chu", "chua", "chuai", "chuan", "chuang", "chui", "chun", "chuo", "ci", "cong", "cou",
    "cu", "cuan", "cui", "cun", "cuo", "da", "dai", "dan", "dang", "dao", "de", "dei", "den",
    "deng", "di", "dia", "dian", "diao", "die", "ding", "diu", "dong", "dou", "du", "duan", "dui",
    "dun", "duo", "e", "ei", "en", "eng", "er", "fa", "fan", "fang", "fei", "fen", "feng", "fiao",
    "fo", "fou", "fu", "ga", "gai", "gan", "gang", "gao", "ge", "gei", "gen", "geng", "gong",
    "gou", "gu", "gua", "guai", "guan", "guang", "gui", "gun", "guo", "ha", "hai", "han", "hang",
    "hao", "he", "hei", "hen", "heng", "hong", "hou", "hu", "hua", "huai", "huan", "huang", "hui",
    "hun", "huo", "ji", "jia", "jian", "jiang", "jiao", "jie", "jin", "jing", "jiong", "jiu", "ju",
    "juan", "jue", "jun", "ka", "kai", "kan", "kang", "kao", "ke", "kei", "ken", "keng", "kong",
    "kou", "ku", "kua", "kuai", "kuan", "kuang", "kui", "kun", "kuo", "la", "lai", "lan", "lang",
    "lao", "le", "lei", "leng", "li", "lia", "lian", "liang", "liao", "lie", "lin", "ling", "liu",
    "lo", "long", "lou", "lu", "luan", "lue", "lun", "luo", "lv", "lve", "ma", "mai", "man",
    "mang", "mao", "me", "mei", "men", "meng", "mi", "mian", "miao", "mie", "min", "ming", "miu",
    "mo", "mou", "mu", "na", "nai", "nan", "nang", "nao", "ne", "nei", "nen", "neng", "ni", "nian",
    "niang", "niao", "nie", "nin", "ning", "niu", "nong", "nou", "nu", "nuan", "nue", "nun", "nuo",
    "nv", "nve", "o", "ou", "pa", "pai", "pan", "pang", "pao", "pei", "pen", "peng", "pi", "pian",
    "piao", "pie", "pin", "ping", "po", "pou", "pu", "qi", "qia", "qian", "qiang", "qiao", "qie",
    "qin", "qing", "qiong", "qiu", "qu", "quan", "que", "qun", "ran", "rang", "rao", "re", "ren",
    "reng", "ri", "rong", "rou", "ru", "rua", "ruan", "rui", "run", "ruo", "sa", "sai", "san",
    "sang", "sao", "se", "sen", "seng", "sha", "shai", "shan", "shang", "shao", "she", "shei",
    "shen", "sheng", "shi", "shou", "shu", "shua", "shuai", "shuan", "shuang", "shui", "shun",
    "shuo", "si", "song", "sou", "su", "suan", "sui", "sun", "suo", "ta", "tai", "tan", "tang",
    "tao", "te", "tei", "teng", "ti", "tian", "tiao", "tie", "ting", "tong", "tou", "tu", "tuan",
    "tui", "tun", "tuo", "wa", "wai", "wan", "wang", "wei", "wen", "weng", "wo", "wu", "xi", "xia",
    "xian", "xiang", "xiao", "xie", "xin", "xing", "xiong", "xiu", "xu", "xuan", "xue", "xun",
    "ya", "yan", "yang", "yao", "ye", "yi", "yin", "ying", "yo", "yong", "you", "yu", "yuan",
    "yue", "yun", "za", "zai", "zan", "zang", "zao", "ze", "zei", "zen", "zeng", "zha", "zhai",
    "zhan", "zhang", "zhao", "zhe", "zhei", "zhen", "zheng", "zhi", "zhong", "zhou", "zhu", "zhua",
    "zhuai", "zhuan", "zhuang", "zhui", "zhun", "zhuo", "zi", "zong", "zou", "zu", "zuan", "zui",
    "zun", "zuo",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinyin_table_is_strictly_sorted() {
        for w in PINYIN_SYLLABLES.windows(2) {
            assert!(
                w[0] < w[1],
                "PINYIN_SYLLABLES out of order: {} >= {}",
                w[0],
                w[1]
            );
        }
    }

    #[test]
    fn distinguishes_japanese_romaji_furigana_and_translations() {
        let jp_roma = classify_secondary_track(&[
            (
                "沈むように溶けてゆくように",
                "shizumu you ni tokete yuku you ni",
            ),
            (
                "二人だけの空が広がる夜に",
                "futari dake no sora ga hirogaru yoru ni",
            ),
        ]);
        assert_eq!(jp_roma.kind, SecondaryKind::Romaji);
        assert!(jp_roma.high_confidence);

        let jp_kana = classify_secondary_track(&[
            ("沈むように溶けてゆくように", "しずむようにとけてゆくように"),
            (
                "二人だけの空が広がる夜に",
                "ふたりだけのそらがひろがるよるに",
            ),
        ]);
        assert_eq!(jp_kana.kind, SecondaryKind::Romaji);
        assert!(jp_kana.high_confidence);

        let jp_zh = classify_secondary_track(&[
            ("沈むように溶けてゆくように", "仿佛沉沦般 仿佛融化般"),
            ("二人だけの空が広がる夜に", "在只属于两人的天空展开的夜晚"),
        ]);
        assert_eq!(jp_zh.kind, SecondaryKind::Translation);
        assert!(jp_zh.high_confidence);

        let jp_en = classify_secondary_track(&[
            (
                "沈むように溶けてゆくように",
                "Like sinking, like melting away",
            ),
            (
                "二人だけの空が広がる夜に",
                "Into the night where only our sky spreads",
            ),
        ]);
        assert_eq!(jp_en.kind, SecondaryKind::Translation);
        assert!(jp_en.high_confidence);
    }

    #[test]
    fn distinguishes_korean_romanization_and_translations() {
        let kr_roma = classify_secondary_track(&[
            ("사랑을 했다 우리가 만나", "sarangeul haetta uriga manna"),
            ("지우지 못할 추억이 됐다", "jiuji mothal chueogi dwaetta"),
        ]);
        assert_eq!(kr_roma.kind, SecondaryKind::Romaji);
        assert!(kr_roma.high_confidence);

        let kr_en = classify_secondary_track(&[
            ("사랑을 했다 우리가 만나", "We fell in love when we met"),
            (
                "지우지 못할 추억이 됐다",
                "It became a memory I can never erase",
            ),
        ]);
        assert_eq!(kr_en.kind, SecondaryKind::Translation);
        assert!(kr_en.high_confidence);

        let kr_zh = classify_secondary_track(&[
            ("사랑을 했다 우리가 만나", "我们相爱过 在相遇之时"),
            ("지우지 못할 추억이 됐다", "成为了无法抹去的回忆"),
        ]);
        assert_eq!(kr_zh.kind, SecondaryKind::Translation);
        assert!(kr_zh.high_confidence);
    }

    #[test]
    fn distinguishes_chinese_pinyin_jyutping_and_translations() {
        let zh_pinyin = classify_secondary_track(&[
            ("我对你想来想去", "wo dui ni xiang lai xiang qu"),
            ("星空下只有我和你", "xing kong xia zhi you wo he ni"),
        ]);
        assert_eq!(zh_pinyin.kind, SecondaryKind::Romaji);
        assert!(zh_pinyin.high_confidence);

        let zh_jyut = classify_secondary_track(&[
            (
                "喜欢你 那双眼动人",
                "hei2 fun1 nei5 naa5 soeng1 ngaan5 dung6 jan4",
            ),
            ("笑声更迷人", "siu3 sing1 gang3 mai4 jan4"),
        ]);
        assert_eq!(zh_jyut.kind, SecondaryKind::Romaji);
        assert!(zh_jyut.high_confidence);

        let zh_en = classify_secondary_track(&[
            ("星空", "Starry Sky"),
            ("这是逐字", "This is word by word"),
        ]);
        assert_eq!(zh_en.kind, SecondaryKind::Translation);
        assert!(zh_en.high_confidence);

        // Hokkien -> Mandarin Chinese translation stays Translation
        let hokkien_zh = classify_secondary_track(&[
            ("我想欲飛去你身邊", "我想要飞去你身边"),
            ("看你過了敢有歡喜", "看你过得是否开心"),
        ]);
        assert_eq!(hokkien_zh.kind, SecondaryKind::Translation);
        assert!(hokkien_zh.high_confidence);
    }
}
