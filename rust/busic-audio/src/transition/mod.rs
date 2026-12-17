//! AutoMix analysis, musical transition planning, WSOLA time-stretching, and DJ EQ mixing.
//!
//! Combines lightweight ONNX models (Beat This! `small0`, Deezer S-KEY, and the bundled
//! Breeze FourStem separator) with clean pure-Rust DSP fallbacks, operating on sample-rate-
//! agnostic timestamps (milliseconds) so 44.1 kHz / 48 kHz / Hi-Res tracks stay aligned.

pub mod mel;
pub mod models;

use std::cmp::Ordering;
use std::f32::consts::PI;

use crate::breeze::ModelBytesLoader;

use self::mel::{ANALYSIS_SAMPLE_RATE, MEL_FPS, compute_flux_and_chroma, stereo_to_mono_22k};

const MAX_ANALYSIS_FRAMES: usize = 48_000 * 30;
const MAX_TEMPO_STRETCH_DELTA: f32 = 0.06;
const MIN_TRANSITION_MS: f64 = 2_800.0;
const MAX_TRANSITION_MS: f64 = 10_500.0;
const MAX_CUE_IN_MS: f64 = 9_500.0;

/// Optional ONNX model loaders for AutoMix. Any missing or failing loader gracefully falls
/// back to the pure-Rust DSP analyzer and 3-band Linkwitz-Riley EQ mixer.
#[derive(Clone, Default)]
pub struct AutoMixModelLoaders {
    pub beat_this: Option<ModelBytesLoader>,
    pub skey: Option<ModelBytesLoader>,
    pub breeze: Option<ModelBytesLoader>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AnalysisBackend {
    #[default]
    DspFallback,
    OnnxBeatThis,
    OnnxFull,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MusicalKey {
    /// Pitch class `0..=11` where `0 = C, 1 = C#/Db, ..., 11 = B`.
    pub pitch_class: u8,
    pub is_major: bool,
    /// Camelot wheel position `1..=12`.
    pub camelot_num: u8,
}

impl MusicalKey {
    pub fn from_pitch(pitch_class: u8, is_major: bool) -> Self {
        let pc = pitch_class % 12;
        // C Major = 8B; moving up a fifth (+7 semitones) increments Camelot by +1.
        // A Minor = 8A (relative minor of C Major).
        let camelot_num = if is_major {
            match pc {
                0 => 8,  // C
                1 => 3,  // Db / C#
                2 => 10, // D
                3 => 5,  // Eb / D#
                4 => 12, // E
                5 => 7,  // F
                6 => 2,  // F# / Gb
                7 => 9,  // G
                8 => 4,  // Ab / G#
                9 => 11, // A
                10 => 6, // Bb
                _ => 1,  // B
            }
        } else {
            match pc {
                0 => 5,  // Cm
                1 => 12, // C#m
                2 => 7,  // Dm
                3 => 2,  // D#m
                4 => 9,  // Em
                5 => 4,  // Fm
                6 => 11, // F#m
                7 => 6,  // Gm
                8 => 1,  // G#m
                9 => 8,  // Am
                10 => 3, // Bbm
                _ => 10, // Bm
            }
        };
        Self {
            pitch_class: pc,
            is_major,
            camelot_num,
        }
    }

    /// Maps Deezer S-KEY's 24-class output order (`A Major..G# Major`, `B minor..Bb minor`).
    pub fn from_skey_index(idx: usize) -> Option<Self> {
        let (pc, is_major) = match idx {
            0 => (9, true),    // A Major
            1 => (10, true),   // Bb Major
            2 => (11, true),   // B Major
            3 => (0, true),    // C Major
            4 => (1, true),    // C# Major
            5 => (2, true),    // D Major
            6 => (3, true),    // D# Major
            7 => (4, true),    // E Major
            8 => (5, true),    // F Major
            9 => (6, true),    // F# Major
            10 => (7, true),   // G Major
            11 => (8, true),   // G# Major
            12 => (11, false), // B minor
            13 => (0, false),  // C minor
            14 => (1, false),  // C# minor
            15 => (2, false),  // D minor
            16 => (3, false),  // D# minor
            17 => (4, false),  // E minor
            18 => (5, false),  // F minor
            19 => (6, false),  // F# minor
            20 => (7, false),  // G minor
            21 => (8, false),  // G# minor
            22 => (9, false),  // A minor
            23 => (10, false), // Bb minor
            _ => return None,
        };
        Some(Self::from_pitch(pc, is_major))
    }

    pub fn camelot_code(self) -> String {
        let letter = if self.is_major { 'B' } else { 'A' };
        format!("{}{}", self.camelot_num, letter)
    }

    pub fn name(self) -> &'static str {
        match (self.pitch_class % 12, self.is_major) {
            (0, true) => "C Maj",
            (1, true) => "Db Maj",
            (2, true) => "D Maj",
            (3, true) => "Eb Maj",
            (4, true) => "E Maj",
            (5, true) => "F Maj",
            (6, true) => "F# Maj",
            (7, true) => "G Maj",
            (8, true) => "Ab Maj",
            (9, true) => "A Maj",
            (10, true) => "Bb Maj",
            (_, true) => "B Maj",
            (0, false) => "C min",
            (1, false) => "C# min",
            (2, false) => "D min",
            (3, false) => "Eb min",
            (4, false) => "E min",
            (5, false) => "F min",
            (6, false) => "F# min",
            (7, false) => "G min",
            (8, false) => "G# min",
            (9, false) => "A min",
            (10, false) => "Bb min",
            (_, false) => "B min",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HarmonicMatch {
    Perfect,
    Harmonic,
    Compatible,
    Clash,
    Unknown,
}

impl HarmonicMatch {
    pub fn is_smooth(self) -> bool {
        matches!(self, Self::Perfect | Self::Harmonic | Self::Compatible)
    }
}

pub fn camelot_compatibility(a: MusicalKey, b: MusicalKey) -> HarmonicMatch {
    let diff = a.camelot_num.abs_diff(b.camelot_num);
    let wheel_dist = diff.min(12 - diff);
    let same_mode = a.is_major == b.is_major;
    if wheel_dist == 0 && same_mode {
        HarmonicMatch::Perfect
    } else if (wheel_dist == 0 && !same_mode) || (wheel_dist == 1 && same_mode) {
        HarmonicMatch::Harmonic
    } else if (wheel_dist == 1 && !same_mode) || (wheel_dist == 2 && same_mode) {
        HarmonicMatch::Compatible
    } else {
        HarmonicMatch::Clash
    }
}

/// Sample-rate-agnostic musical analysis for a track (timestamps in track-absolute ms).
#[derive(Debug, Clone, PartialEq)]
pub struct TrackAnalysis {
    pub bpm: Option<f32>,
    pub beat_period_ms: Option<f64>,
    pub beats_per_bar: u8,
    pub beats_ms: Vec<f64>,
    pub downbeats_ms: Vec<f64>,
    pub bpm_confidence: f32,
    pub key: Option<MusicalKey>,
    pub key_confidence: f32,
    pub loudness_rms: f32,
    pub first_active_ms: f64,
    pub last_active_ms: f64,
    pub first_vocal_ms: Option<f64>,
    pub last_vocal_ms: Option<f64>,
    pub backend: AnalysisBackend,
}

impl Default for TrackAnalysis {
    fn default() -> Self {
        Self {
            bpm: None,
            beat_period_ms: None,
            beats_per_bar: 4,
            beats_ms: Vec::new(),
            downbeats_ms: Vec::new(),
            bpm_confidence: 0.0,
            key: None,
            key_confidence: 0.0,
            loudness_rms: 0.16,
            first_active_ms: 0.0,
            last_active_ms: 0.0,
            first_vocal_ms: None,
            last_vocal_ms: None,
            backend: AnalysisBackend::DspFallback,
        }
    }
}

impl TrackAnalysis {
    /// Returns the first detected downbeat (or extrapolated bar grid) at or after `time_ms`.
    pub fn next_downbeat_ms(&self, time_ms: f64) -> Option<f64> {
        let period = self.beat_period_ms.filter(|&p| p >= 200.0)?;
        let bar_ms = period * self.beats_per_bar.clamp(2, 6) as f64;
        if let Some(&db) = self.downbeats_ms.iter().find(|&&t| t >= time_ms - 1.0) {
            return Some(db.max(time_ms));
        }
        if let Some(&anchor) = self.downbeats_ms.last() {
            let steps = ((time_ms - anchor) / bar_ms).ceil().max(0.0);
            return Some(anchor + steps * bar_ms);
        }
        self.next_beat_ms(time_ms)
    }

    /// Returns the first detected beat (or extrapolated beat grid) at or after `time_ms`.
    pub fn next_beat_ms(&self, time_ms: f64) -> Option<f64> {
        let period = self.beat_period_ms.filter(|&p| p >= 200.0)?;
        if let Some(&b) = self.beats_ms.iter().find(|&&t| t >= time_ms - 1.0) {
            return Some(b.max(time_ms));
        }
        let anchor = self.beats_ms.last().copied().unwrap_or(0.0);
        if time_ms <= anchor {
            return Some(anchor);
        }
        let steps = ((time_ms - anchor) / period).ceil().max(0.0);
        Some(anchor + steps * period)
    }

    /// Merges an earlier/later window's analysis, preferring higher-confidence tempo & key
    /// while keeping the most recent beat timestamps for accurate phase extrapolation.
    pub fn merge_from(&mut self, newer: TrackAnalysis) {
        if newer.bpm.is_some()
            && (self.bpm.is_none()
                || newer.backend != AnalysisBackend::DspFallback
                || newer.bpm_confidence >= self.bpm_confidence * 0.85)
        {
            self.bpm = newer.bpm;
            self.beat_period_ms = newer.beat_period_ms;
            self.beats_per_bar = newer.beats_per_bar;
            self.bpm_confidence = newer.bpm_confidence;
            self.backend = newer.backend;
        }
        if !newer.beats_ms.is_empty() {
            self.beats_ms = newer.beats_ms;
        }
        if !newer.downbeats_ms.is_empty() {
            self.downbeats_ms = newer.downbeats_ms;
        }
        if newer.key.is_some() && (self.key.is_none() || newer.key_confidence > self.key_confidence)
        {
            self.key = newer.key;
            self.key_confidence = newer.key_confidence;
        }
        if newer.loudness_rms > 0.01 {
            self.loudness_rms = newer.loudness_rms;
        }
        if newer.last_vocal_ms.is_some() {
            self.last_vocal_ms = newer.last_vocal_ms;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransitionStyle {
    BeatMatch,
    StemVocal,
    PhraseFade,
    Gapless,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TransitionPlan {
    pub style: TransitionStyle,
    /// Target outgoing track position (ms) to begin the crossfade (snapped to a downbeat/beat).
    pub cue_out_ms: f64,
    /// Starting position (ms) inside the incoming track (snapped to intro downbeat/active audio).
    pub cue_in_ms: f64,
    /// Crossfade duration (ms).
    pub duration_ms: f64,
    /// Initial WSOLA tempo ratio applied to the incoming track (`> 1` speeds up).
    pub initial_tempo_ratio: f32,
    /// Loudness-matching gain applied to incoming track at transition start (ramps to 1.0).
    pub incoming_gain_match: f32,
    /// Extra mid-band dip around the midpoint (`0.0..=0.45`) for clash/vocal separation.
    pub mid_scoop: f32,
    /// Whether to apply a DJ low-end bass swap around `p = 0.5`.
    pub bass_swap: bool,
    /// Whether live outgoing Breeze vocal ducking should engage.
    pub duck_outgoing_vocals: bool,
    /// Whether pre-separated incoming Breeze vocal ducking should engage.
    pub duck_incoming_vocals: bool,
    pub beat_matched: bool,
    pub harmonic_match: HarmonicMatch,
}

/// UI-facing metadata emitted when an AutoMix transition begins.
#[derive(Debug, Clone, PartialEq)]
pub struct TransitionInfo {
    pub duration_ms: u64,
    pub next_track_id: String,
    pub next_title: String,
    pub from_bpm: Option<f32>,
    pub to_bpm: Option<f32>,
    pub from_key: Option<String>,
    pub to_key: Option<String>,
    pub harmonic_match: bool,
    pub beat_matched: bool,
    pub stem_assisted: bool,
    pub style: TransitionStyle,
}

pub struct FittedBeatGrid {
    pub bpm: Option<f32>,
    pub beat_period_ms: Option<f64>,
    pub beats_per_bar: u8,
    pub confidence: f32,
}

/// Fits a precise tempo and meter from beat and downbeat timestamps (ms) using robust
/// integer-index least squares so 20 ms model frame quantization does not skew BPM.
pub fn fit_beat_grid_from_times(
    beats_ms: &[f64],
    downbeats_ms: &[f64],
    peak_prob: f32,
) -> FittedBeatGrid {
    if beats_ms.len() < 4 {
        return FittedBeatGrid {
            bpm: None,
            beat_period_ms: None,
            beats_per_bar: 4,
            confidence: 0.0,
        };
    }

    let mut intervals: Vec<f64> = beats_ms
        .windows(2)
        .map(|w| w[1] - w[0])
        .filter(|&dt| (250.0..=1500.0).contains(&dt))
        .collect();
    if intervals.len() < 3 {
        return FittedBeatGrid {
            bpm: None,
            beat_period_ms: None,
            beats_per_bar: 4,
            confidence: 0.0,
        };
    }
    intervals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
    let med = intervals[intervals.len() / 2];

    // Walk beats assigning integer beat indices; allow up to 3 skipped beats.
    let mut best_chain: Vec<(f64, f64)> = Vec::new();
    let mut cur_chain: Vec<(f64, f64)> = vec![(0.0, beats_ms[0])];
    let mut cur_k = 0.0f64;
    for &t in &beats_ms[1..] {
        let dt = t - cur_chain.last().unwrap().1;
        let step_f = dt / med;
        let step = step_f.round();
        if (1.0..=4.0).contains(&step) && (step_f - step).abs() <= 0.22 * step {
            cur_k += step;
            cur_chain.push((cur_k, t));
        } else {
            if cur_chain.len() > best_chain.len() {
                best_chain = std::mem::take(&mut cur_chain);
            } else {
                cur_chain.clear();
            }
            cur_k = 0.0;
            cur_chain.push((0.0, t));
        }
    }
    if cur_chain.len() > best_chain.len() {
        best_chain = cur_chain;
    }

    let period_ms = if best_chain.len() >= 4 {
        let n = best_chain.len() as f64;
        let sum_k: f64 = best_chain.iter().map(|(k, _)| *k).sum();
        let sum_t: f64 = best_chain.iter().map(|(_, t)| *t).sum();
        let mean_k = sum_k / n;
        let mean_t = sum_t / n;
        let mut num = 0.0;
        let mut den = 0.0;
        for (k, t) in &best_chain {
            let dk = k - mean_k;
            num += dk * (t - mean_t);
            den += dk * dk;
        }
        if den > 1e-6 { num / den } else { med }
    } else {
        med
    };

    if !(250.0..=1500.0).contains(&period_ms) {
        return FittedBeatGrid {
            bpm: None,
            beat_period_ms: None,
            beats_per_bar: 4,
            confidence: 0.0,
        };
    }

    let bpm = (60_000.0 / period_ms) as f32;
    let inliers = intervals
        .iter()
        .filter(|&&dt| ((dt - period_ms) / period_ms).abs() <= 0.10)
        .count();
    let regularity = inliers as f32 / intervals.len() as f32;
    let coverage = (best_chain.len() as f32 / beats_ms.len() as f32).clamp(0.0, 1.0);
    let confidence =
        (regularity * 0.55 + coverage * 0.20 + peak_prob.clamp(0.0, 1.0) * 0.25).clamp(0.0, 1.0);

    let mut bar_counts = [0usize; 7];
    for w in downbeats_ms.windows(2) {
        let beats = ((w[1] - w[0]) / period_ms).round() as isize;
        if (2..=6).contains(&beats) {
            bar_counts[beats as usize] += 1;
        }
    }
    let beats_per_bar = (2..=6)
        .max_by_key(|&b| (bar_counts[b], if b == 4 { 1 } else { 0 }))
        .filter(|&b| bar_counts[b] > 0)
        .unwrap_or(4) as u8;

    FittedBeatGrid {
        bpm: Some(bpm),
        beat_period_ms: Some(period_ms),
        beats_per_bar,
        confidence,
    }
}

/// Computes active RMS loudness (excluding silence) and active audio span (ms).
pub fn compute_loudness_and_active_bounds(mono: &[f32], sample_rate: u32) -> (f32, f64, f64) {
    if mono.is_empty() || sample_rate == 0 {
        return (0.16, 0.0, 0.0);
    }
    let hop = (sample_rate as usize / 20).max(1); // 50 ms
    let mut rms_frames = Vec::with_capacity(mono.len() / hop + 1);
    let mut peak_rms = 0.0f32;
    for chunk in mono.chunks(hop) {
        let sum: f32 = chunk.iter().map(|&s| s * s).sum();
        let r = (sum / chunk.len() as f32).sqrt();
        peak_rms = peak_rms.max(r);
        rms_frames.push(r);
    }
    if peak_rms < 1e-4 {
        return (0.02, 0.0, 0.0);
    }
    let active_thresh = (peak_rms * 0.08).max(0.012);
    let first_idx = rms_frames
        .iter()
        .position(|&r| r >= active_thresh)
        .unwrap_or(0);
    let last_idx = rms_frames
        .iter()
        .rposition(|&r| r >= active_thresh)
        .unwrap_or(first_idx);

    let mut active_vals: Vec<f32> = rms_frames
        .iter()
        .copied()
        .filter(|&r| r >= active_thresh)
        .collect();
    let loudness = if active_vals.is_empty() {
        peak_rms
    } else {
        active_vals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
        // 65th percentile active RMS approximates perceived steady loudness without intro bias.
        active_vals[(active_vals.len() * 65 / 100).min(active_vals.len() - 1)]
    };

    let frame_ms = hop as f64 * 1000.0 / sample_rate as f64;
    (
        loudness.clamp(0.01, 0.9),
        first_idx as f64 * frame_ms,
        (last_idx + 1) as f64 * frame_ms,
    )
}

/// Pure-Rust DSP fallback analyzer (spectral-flux autocorrelation BPM + Krumhansl-Schmuckler
/// chroma key + loudness/silence bounds). Used when ONNX Runtime or model assets are absent.
pub fn analyze_track_dsp(mono: &[f32], sample_rate: u32, window_start_ms: f64) -> TrackAnalysis {
    if sample_rate == 0 || mono.len() < sample_rate as usize * 2 {
        return TrackAnalysis::default();
    }
    let (loudness_rms, first_active, last_active) =
        compute_loudness_and_active_bounds(mono, sample_rate);
    let mono_22k_owned;
    let mono_22k = if sample_rate == ANALYSIS_SAMPLE_RATE {
        mono
    } else {
        mono_22k_owned = mel::resample_mono_sinc(mono, sample_rate, ANALYSIS_SAMPLE_RATE);
        &mono_22k_owned
    };

    let (flux, chroma) = compute_flux_and_chroma(mono_22k);
    let (key, key_confidence) = estimate_key_ks(&chroma);

    if flux.len() < 120 {
        return TrackAnalysis {
            key,
            key_confidence,
            loudness_rms,
            first_active_ms: first_active,
            last_active_ms: last_active,
            ..TrackAnalysis::default()
        };
    }

    // Local mean subtraction (adaptive onset novelty curve).
    let mut novelty = vec![0.0f32; flux.len()];
    let half_w = 12usize;
    let mut sum_sq = 0.0f32;
    for i in 0..flux.len() {
        let lo = i.saturating_sub(half_w);
        let hi = (i + half_w).min(flux.len() - 1);
        let mean: f32 = flux[lo..=hi].iter().sum::<f32>() / (hi - lo + 1) as f32;
        let v = (flux[i] - mean * 1.05).max(0.0);
        novelty[i] = v;
        sum_sq += v * v;
    }
    if sum_sq < 1e-4 {
        return TrackAnalysis {
            key,
            key_confidence,
            loudness_rms,
            first_active_ms: first_active,
            last_active_ms: last_active,
            ..TrackAnalysis::default()
        };
    }

    // Autocorrelation over lags covering 68..=180 BPM at 50 fps, with harmonic reinforcement.
    let min_lag = ((60.0 * MEL_FPS) / 180.0).floor() as usize; // ~16
    let max_lag = ((60.0 * MEL_FPS) / 68.0).ceil() as usize; // ~45
    let mut ac = vec![0.0f32; max_lag * 2 + 2];
    for lag in min_lag..ac.len().min(novelty.len() / 2) {
        let count = novelty.len() - lag;
        let mut dot = 0.0f32;
        for i in 0..count {
            dot += novelty[i] * novelty[i + lag];
        }
        ac[lag] = dot / count as f32;
    }

    let mut best_lag = 0usize;
    let mut best_score = 0.0f32;
    let mut avg_score = 0.0f32;
    let mut n_scored = 0usize;
    for lag in min_lag..=max_lag {
        let bpm = 60.0 * MEL_FPS as f32 / lag as f32;
        // Mild Gaussian tempo prior centered near 118 BPM (reduces double/half-time flips).
        let prior = (-0.5 * ((bpm / 118.0).ln() / 0.48).powi(2)).exp();
        let h2 = ac.get(lag * 2).copied().unwrap_or(0.0);
        let score = (ac[lag] + 0.55 * h2) * prior;
        avg_score += score;
        n_scored += 1;
        if score > best_score {
            best_score = score;
            best_lag = lag;
        }
    }
    avg_score /= n_scored.max(1) as f32;

    if best_lag == 0 || avg_score <= 1e-9 || best_score / avg_score < 1.35 {
        return TrackAnalysis {
            key,
            key_confidence,
            loudness_rms,
            first_active_ms: first_active,
            last_active_ms: last_active,
            ..TrackAnalysis::default()
        };
    }

    // Parabolic interpolation on the autocorrelation peak.
    let refined_lag = if best_lag > min_lag && best_lag < max_lag {
        let y0 = ac[best_lag - 1];
        let y1 = ac[best_lag];
        let y2 = ac[best_lag + 1];
        let denom = y0 - 2.0 * y1 + y2;
        if denom < -1e-9 {
            best_lag as f64 + (0.5 * (y0 - y2) / denom).clamp(-0.5, 0.5) as f64
        } else {
            best_lag as f64
        }
    } else {
        best_lag as f64
    };

    let period_ms = refined_lag * (1000.0 / MEL_FPS);
    let bpm = (60_000.0 / period_ms) as f32;

    // Pick phase maximizing summed novelty at `phase + k * refined_lag`.
    let lag_int = best_lag.max(1);
    let mut best_phase = 0usize;
    let mut best_phase_score = f32::NEG_INFINITY;
    for ph in 0..lag_int {
        let mut s = 0.0f32;
        let mut k = 0usize;
        loop {
            let idx = (ph as f64 + k as f64 * refined_lag).round() as usize;
            if idx >= novelty.len() {
                break;
            }
            s += novelty[idx];
            k += 1;
        }
        if s > best_phase_score {
            best_phase_score = s;
            best_phase = ph;
        }
    }

    let mut beats_ms = Vec::new();
    let mut k = 0usize;
    loop {
        let t_frames = best_phase as f64 + k as f64 * refined_lag;
        if t_frames >= novelty.len() as f64 {
            break;
        }
        beats_ms.push(window_start_ms + t_frames * (1000.0 / MEL_FPS));
        k += 1;
    }

    let confidence = ((best_score / avg_score - 1.35) / 2.2).clamp(0.1, 0.85);
    TrackAnalysis {
        bpm: Some(bpm),
        beat_period_ms: Some(period_ms),
        beats_per_bar: 4,
        beats_ms,
        downbeats_ms: Vec::new(),
        bpm_confidence: confidence,
        key,
        key_confidence,
        loudness_rms,
        first_active_ms: first_active,
        last_active_ms: last_active,
        first_vocal_ms: None,
        last_vocal_ms: None,
        backend: AnalysisBackend::DspFallback,
    }
}

fn estimate_key_ks(chroma: &[f32; 12]) -> (Option<MusicalKey>, f32) {
    const MAJOR: [f32; 12] = [
        6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88,
    ];
    const MINOR: [f32; 12] = [
        6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17,
    ];

    let mean_c = chroma.iter().sum::<f32>() / 12.0;
    let var_c: f32 = chroma.iter().map(|&v| (v - mean_c).powi(2)).sum();
    if var_c < 1e-6 {
        return (None, 0.0);
    }

    let corr = |profile: &[f32; 12], shift: usize| -> f32 {
        let mean_p = profile.iter().sum::<f32>() / 12.0;
        let mut num = 0.0f32;
        let mut var_p = 0.0f32;
        for i in 0..12 {
            let dc = chroma[(i + shift) % 12] - mean_c;
            let dp = profile[i] - mean_p;
            num += dc * dp;
            var_p += dp * dp;
        }
        num / (var_c * var_p).sqrt().max(1e-9)
    };

    let mut best_key = None;
    let mut best = f32::NEG_INFINITY;
    let mut second = f32::NEG_INFINITY;
    for pc in 0..12usize {
        for &(profile, is_major) in &[(&MAJOR, true), (&MINOR, false)] {
            let r = corr(profile, pc);
            if r > best {
                second = best;
                best = r;
                best_key = Some(MusicalKey::from_pitch(pc as u8, is_major));
            } else if r > second {
                second = r;
            }
        }
    }
    if best < 0.35 || (best - second) < 0.04 {
        return (None, 0.0);
    }
    (best_key, ((best - second) / 0.28).clamp(0.0, 0.75))
}

/// Convenience stereo entry point backed by the improved pure-Rust DSP analyzer.
pub fn analyze_bpm(samples: &[f32], sample_rate: u32) -> TrackAnalysis {
    let frames = (samples.len() / 2).min(MAX_ANALYSIS_FRAMES);
    if sample_rate == 0 || frames < sample_rate as usize * 2 {
        return TrackAnalysis::default();
    }
    let mono_22k = stereo_to_mono_22k(&samples[..frames * 2], sample_rate);
    analyze_track_dsp(&mono_22k, ANALYSIS_SAMPLE_RATE, 0.0)
}

/// Returns the first beat at or after `frame` for a given `sample_rate`.
pub fn next_beat_frame(frame: usize, sample_rate: u32, analysis: &TrackAnalysis) -> usize {
    if sample_rate == 0 {
        return frame;
    }
    let time_ms = frame as f64 * 1000.0 / sample_rate as f64;
    let Some(beat_ms) = analysis.next_beat_ms(time_ms) else {
        return frame;
    };
    (beat_ms * sample_rate as f64 / 1000.0).round().max(0.0) as usize
}

/// Finds the closest tempo ratio (including half-time and double-time) aligning `to_bpm`
/// onto `from_bpm`. Returns `Some(ratio)` only if within `±MAX_TEMPO_STRETCH_DELTA`.
pub fn match_tempo_ratio(from_bpm: f32, to_bpm: f32) -> Option<f32> {
    if !(40.0..=240.0).contains(&from_bpm) || !(40.0..=240.0).contains(&to_bpm) {
        return None;
    }
    let mut best_ratio = None;
    let mut best_err = f32::INFINITY;
    for mult in [1.0f32, 2.0, 0.5] {
        let ratio = from_bpm / (to_bpm * mult);
        let err = (ratio - 1.0).abs();
        if err <= MAX_TEMPO_STRETCH_DELTA && err < best_err {
            best_err = err;
            best_ratio = Some(ratio);
        }
    }
    best_ratio
}

/// Builds an intelligent DJ transition plan from outgoing and incoming track analyses.
pub fn plan_transition(
    current: &TrackAnalysis,
    next: &TrackAnalysis,
    current_duration_ms: i64,
    current_pos_ms: i64,
    next_duration_ms: i64,
    has_incoming_vocals: bool,
    breeze_fast_for_live: bool,
) -> TransitionPlan {
    let dur_ms = current_duration_ms.max(0) as f64;
    let pos_ms = current_pos_ms.max(0) as f64;
    let remaining_ms = (dur_ms - pos_ms).max(0.0);

    // Very short tracks or unknown duration: clean gapless promotion with minimal fade.
    if dur_ms < 10_000.0 || remaining_ms < 1_500.0 {
        return TransitionPlan {
            style: TransitionStyle::Gapless,
            cue_out_ms: (dur_ms - 400.0).max(pos_ms),
            cue_in_ms: next.first_active_ms.min(2_000.0),
            duration_ms: remaining_ms.min(400.0).max(50.0),
            initial_tempo_ratio: 1.0,
            incoming_gain_match: 1.0,
            mid_scoop: 0.0,
            bass_swap: false,
            duck_outgoing_vocals: false,
            duck_incoming_vocals: false,
            beat_matched: false,
            harmonic_match: HarmonicMatch::Unknown,
        };
    }

    let harmonic_match = match (current.key, next.key) {
        (Some(a), Some(b)) => camelot_compatibility(a, b),
        _ => HarmonicMatch::Unknown,
    };

    let tempo_ratio = match (current.bpm, next.bpm) {
        (Some(from), Some(to)) if current.bpm_confidence >= 0.45 && next.bpm_confidence >= 0.45 => {
            match_tempo_ratio(from, to)
        }
        _ => None,
    };
    let beat_matched = tempo_ratio.is_some();

    // Gentle loudness matching (±4 dB), smoothly released back to 1.0 over the second half.
    let raw_gain = if next.loudness_rms > 0.02 && current.loudness_rms > 0.02 {
        (current.loudness_rms / next.loudness_rms).powf(0.75)
    } else {
        1.0
    };
    let incoming_gain_match = raw_gain.clamp(0.63, 1.58);

    // Choose musical bar count based on tempo & harmonic compatibility.
    let mut duration_ms = if let (true, Some(period_ms)) = (beat_matched, current.beat_period_ms) {
        let bpb = current.beats_per_bar.clamp(2, 6) as f64;
        let bar_ms = period_ms * bpb;
        let desired_bars = match harmonic_match {
            HarmonicMatch::Perfect | HarmonicMatch::Harmonic => {
                if bar_ms < 2_200.0 {
                    4.0
                } else {
                    2.0
                }
            }
            HarmonicMatch::Compatible | HarmonicMatch::Unknown => {
                if bar_ms < 2_200.0 {
                    3.0
                } else {
                    2.0
                }
            }
            HarmonicMatch::Clash => {
                if bar_ms < 2_200.0 {
                    2.0
                } else {
                    1.0
                }
            }
        };
        (desired_bars * bar_ms).clamp(MIN_TRANSITION_MS, MAX_TRANSITION_MS)
    } else {
        match harmonic_match {
            HarmonicMatch::Perfect | HarmonicMatch::Harmonic => 6_500.0,
            HarmonicMatch::Compatible | HarmonicMatch::Unknown => 5_500.0,
            HarmonicMatch::Clash => 3_800.0,
        }
    };

    // Never consume more than ~30% of either track or what remains in the outgoing track.
    let max_by_current = (dur_ms * 0.30).min((remaining_ms - 120.0).max(400.0));
    let max_by_next = if next_duration_ms > 0 {
        (next_duration_ms as f64 * 0.35).max(1_000.0)
    } else {
        MAX_TRANSITION_MS
    };
    duration_ms = duration_ms.min(max_by_current).min(max_by_next).max(400.0);

    // Trim leading silence on the incoming track, then snap cue-in to a downbeat.
    let active_floor = next.first_active_ms.clamp(0.0, MAX_CUE_IN_MS);
    let mut cue_in_ms = if beat_matched {
        next.next_downbeat_ms(active_floor)
            .filter(|&t| t <= active_floor + 4_500.0 && t <= MAX_CUE_IN_MS)
            .or_else(|| {
                next.next_beat_ms(active_floor)
                    .filter(|&t| t <= active_floor + 2_000.0)
            })
            .unwrap_or(active_floor)
    } else {
        active_floor
    };

    // Vocal-clash avoidance on incoming intro.
    let mut incoming_vocal_overlap = false;
    if let Some(first_vox) = next.first_vocal_ms {
        let intro_budget = first_vox - cue_in_ms;
        if intro_budget > duration_ms + 3_500.0 && beat_matched {
            // Long instrumental intro: jump forward to a downbeat close to `first_vox - duration`.
            let target = (first_vox - duration_ms).clamp(active_floor, MAX_CUE_IN_MS);
            if let Some(db) = next.next_downbeat_ms(target) {
                if db <= MAX_CUE_IN_MS && db + MIN_TRANSITION_MS <= first_vox + 1_500.0 {
                    cue_in_ms = db;
                }
            }
        } else if intro_budget >= MIN_TRANSITION_MS && intro_budget < duration_ms {
            // Align transition finish right before incoming vocals enter (no vocal clash!).
            duration_ms = intro_budget;
        } else if intro_budget < duration_ms * 0.85 {
            incoming_vocal_overlap = true;
            if !has_incoming_vocals && !breeze_fast_for_live {
                // Without stem separation, keep vocal-over-vocal overlap compact.
                duration_ms = duration_ms
                    .min(4_500.0)
                    .max(MIN_TRANSITION_MS.min(duration_ms));
            }
        }
    }

    // Snap cue-out to outgoing vocal exit when available (with a small breath margin),
    // otherwise anchor to `duration - duration_ms`, then snap to the next downbeat/beat.
    let natural_cue_out = (dur_ms - duration_ms).max(pos_ms);
    let mut cue_out_ms = if let Some(last_vox) = current.last_vocal_ms {
        let after_vox = last_vox + 450.0;
        if after_vox >= dur_ms - MAX_TRANSITION_MS - 1_500.0
            && after_vox <= natural_cue_out + 1_500.0
        {
            after_vox.max(pos_ms)
        } else {
            natural_cue_out
        }
    } else {
        natural_cue_out
    };

    if beat_matched {
        // Prefer starting on a downbeat within ±2.5 s of the target cue-out.
        let search_from = (cue_out_ms - 1_200.0).max(pos_ms);
        if let Some(db) = current.next_downbeat_ms(search_from) {
            if db <= cue_out_ms + 2_200.0 && db + MIN_TRANSITION_MS.min(duration_ms) <= dur_ms {
                cue_out_ms = db;
            }
        } else if let Some(b) = current.next_beat_ms(cue_out_ms) {
            if b <= cue_out_ms + 900.0 && b + MIN_TRANSITION_MS.min(duration_ms) <= dur_ms {
                cue_out_ms = b;
            }
        }
    }

    // Clamp duration with a small safety margin so we finish cleanly before outgoing EOF.
    let avail_after_cue = (dur_ms - cue_out_ms - 250.0).max(400.0);
    duration_ms = duration_ms.min(avail_after_cue);

    let duck_outgoing_vocals = breeze_fast_for_live && duration_ms >= 2_500.0;
    let duck_incoming_vocals =
        has_incoming_vocals && incoming_vocal_overlap && duration_ms >= 2_500.0;
    let stem_assisted = duck_outgoing_vocals || duck_incoming_vocals;

    let mid_scoop = match harmonic_match {
        HarmonicMatch::Clash => 0.36,
        HarmonicMatch::Compatible | HarmonicMatch::Unknown => {
            if incoming_vocal_overlap && !stem_assisted {
                0.30
            } else {
                0.14
            }
        }
        HarmonicMatch::Perfect | HarmonicMatch::Harmonic => 0.08,
    };

    let bass_swap = beat_matched || duration_ms >= 3_500.0;
    let style = if duration_ms < 1_800.0 {
        TransitionStyle::Gapless
    } else if beat_matched && stem_assisted {
        TransitionStyle::StemVocal
    } else if beat_matched {
        TransitionStyle::BeatMatch
    } else {
        TransitionStyle::PhraseFade
    };

    TransitionPlan {
        style,
        cue_out_ms,
        cue_in_ms,
        duration_ms,
        initial_tempo_ratio: tempo_ratio.unwrap_or(1.0),
        incoming_gain_match,
        mid_scoop,
        bass_swap,
        duck_outgoing_vocals,
        duck_incoming_vocals,
        beat_matched,
        harmonic_match,
    }
}

/// Offline WSOLA time-stretching helper. `tempo_ratio > 1` makes the audio faster.
pub fn time_stretch_stereo(input: &[f32], sample_rate: u32, tempo_ratio: f32) -> Vec<f32> {
    let ratio = tempo_ratio.clamp(0.90, 1.10);
    if input.len() < 4 || (ratio - 1.0).abs() < 0.0005 {
        return input.to_vec();
    }
    let mut stretcher = StreamingWsola::new(sample_rate.max(8_000));
    stretcher.set_ratio(ratio);
    stretcher.push_stereo(input);
    stretcher.flush();
    let mut out = Vec::new();
    let avail = stretcher.available_frames();
    stretcher.pull_stereo(avail, &mut out);
    let target_frames = ((input.len() / 2) as f64 / ratio as f64).round() as usize;
    if out.len() > target_frames * 2 {
        out.truncate(target_frames * 2);
    }
    out
}

/// SoundTouch-style continuous streaming WSOLA time stretcher.
///
/// Uses a ~82 ms sequence with a ~12 ms raised-cosine splice overlap (keeping ~85% of the
/// stereo waveform untouched to avoid hollow 50%-overlap phasing) and a ~36 ms seek window
/// (covering fundamental bass periods down to ~28 Hz so the matcher never pins against a
/// boundary wall and stutters). Coarse correlation runs on an alias-free 4x box-averaged
/// mono buffer followed by exact `stride = 1` refinement.
pub struct StreamingWsola {
    sample_rate: u32,
    ratio: f32,
    sequence_len: usize,
    overlap_len: usize,
    step_out: usize,
    seek_radius: usize,
    fade: Vec<f32>,
    input: Vec<f32>,
    /// 4x box-averaged mono samples of `input` (aligned to 4-frame blocks) for fast coarse search.
    mono_4x: Vec<f32>,
    nominal_input_pos: f64,
    /// Frame index in `input` immediately after the last emitted segment's `step_out` frames;
    /// `input[prev_tail_start .. prev_tail_start + overlap_len]` is the continuation template.
    prev_tail_start: Option<usize>,
    ready: Vec<f32>,
    ready_offset: usize,
    ref_4x_scratch: Vec<f32>,
}

impl StreamingWsola {
    pub fn new(sample_rate: u32) -> Self {
        let sr = sample_rate.max(8_000) as usize;
        // Round geometry to multiples of 4 frames for clean 4x decimation alignment.
        let round4 = |v: usize| (v / 4).max(4) * 4;
        let sequence_len = round4((sr * 82) / 1000).clamp(1024, 4096);
        let overlap_len = round4((sr * 12) / 1000).clamp(128, sequence_len / 4);
        let step_out = sequence_len - overlap_len;
        let seek_radius = round4((sr * 18) / 1000).clamp(256, 1024);
        let fade: Vec<f32> = (0..overlap_len)
            .map(|n| 0.5 - 0.5 * (PI * n as f32 / overlap_len as f32).cos())
            .collect();
        Self {
            sample_rate: sr as u32,
            ratio: 1.0,
            sequence_len,
            overlap_len,
            step_out,
            seek_radius,
            fade,
            input: Vec::new(),
            mono_4x: Vec::new(),
            nominal_input_pos: 0.0,
            prev_tail_start: None,
            ready: Vec::new(),
            ready_offset: 0,
            ref_4x_scratch: vec![0.0; overlap_len / 4],
        }
    }

    pub fn reconfigure(&mut self, sample_rate: u32) {
        let sr = sample_rate.max(8_000);
        if self.sample_rate != sr {
            *self = Self::new(sr);
        }
    }

    pub fn reset(&mut self) {
        let sr = self.sample_rate;
        *self = Self::new(sr);
    }

    pub fn ratio(&self) -> f32 {
        self.ratio
    }

    pub fn set_ratio(&mut self, ratio: f32) {
        self.ratio = ratio.clamp(0.90, 1.10);
    }

    pub fn available_frames(&self) -> usize {
        self.ready.len().saturating_sub(self.ready_offset) / 2
    }

    pub fn push_stereo(&mut self, samples: &[f32]) {
        let even = samples.len() & !1;
        if even == 0 {
            return;
        }
        let prev_blocks = self.input.len() / 8;
        self.input.extend_from_slice(&samples[..even]);
        let new_blocks = self.input.len() / 8;
        self.mono_4x.reserve(new_blocks.saturating_sub(prev_blocks));
        for b in prev_blocks..new_blocks {
            let i = b * 8;
            let sum = self.input[i]
                + self.input[i + 1]
                + self.input[i + 2]
                + self.input[i + 3]
                + self.input[i + 4]
                + self.input[i + 5]
                + self.input[i + 6]
                + self.input[i + 7];
            self.mono_4x.push(sum * 0.125);
        }
        self.render_available();
    }

    /// Emits any remaining unemitted input frames directly when input reaches EOF.
    pub fn flush(&mut self) {
        let input_frames = self.input.len() / 2;
        let cont = self.prev_tail_start.unwrap_or(0).min(input_frames);
        if cont < input_frames {
            self.ready
                .extend_from_slice(&self.input[cont * 2..input_frames * 2]);
        }
        self.input.clear();
        self.mono_4x.clear();
        self.prev_tail_start = None;
        self.nominal_input_pos = 0.0;
    }

    /// Seamlessly hands off from stretched output back to untouched raw `input` frames.
    /// Because every emitted segment ends cleanly right before `prev_tail_start` (with no
    /// half-windowed tail remaining in `ready`), continuing from `input[prev_tail_start..]`
    /// is bit-exact and click-free even if `nominal_input_pos` differs slightly.
    pub fn drain_to_raw(&mut self, out: &mut Vec<f32>) {
        let ready_frames = self.available_frames();
        if ready_frames > 0 {
            self.pull_stereo(ready_frames, out);
        }
        let input_frames = self.input.len() / 2;
        let cont = self.prev_tail_start.unwrap_or(0).min(input_frames);
        if cont < input_frames {
            out.extend_from_slice(&self.input[cont * 2..input_frames * 2]);
        }
        self.reset();
    }

    pub fn pull_stereo(&mut self, frames: usize, out: &mut Vec<f32>) -> usize {
        let take = frames.min(self.available_frames());
        if take == 0 {
            return 0;
        }
        let samples = take * 2;
        out.extend_from_slice(&self.ready[self.ready_offset..self.ready_offset + samples]);
        self.ready_offset += samples;
        if self.ready_offset >= self.ready.len() {
            self.ready.clear();
            self.ready_offset = 0;
        } else if self.ready_offset >= 65_536 {
            self.ready.drain(..self.ready_offset);
            self.ready_offset = 0;
        }
        take
    }

    fn render_available(&mut self) {
        loop {
            let input_frames = self.input.len() / 2;
            let expected = self.nominal_input_pos.round().max(0.0) as usize;
            let min_needed = expected + self.sequence_len + self.seek_radius;
            let ref_needed = self
                .prev_tail_start
                .map(|p| p + self.overlap_len)
                .unwrap_or(0);
            if input_frames < min_needed.max(ref_needed) {
                break;
            }

            let start = self.choose_splice_start(expected, input_frames);
            self.ready.reserve(self.step_out * 2);
            if let Some(prev_tail) = self.prev_tail_start {
                if start == prev_tail {
                    self.ready
                        .extend_from_slice(&self.input[start * 2..(start + self.step_out) * 2]);
                } else {
                    for n in 0..self.overlap_len {
                        let w = self.fade[n];
                        let a = (prev_tail + n) * 2;
                        let b = (start + n) * 2;
                        self.ready
                            .push(self.input[a] * (1.0 - w) + self.input[b] * w);
                        self.ready
                            .push(self.input[a + 1] * (1.0 - w) + self.input[b + 1] * w);
                    }
                    let body_start = (start + self.overlap_len) * 2;
                    let body_end = (start + self.step_out) * 2;
                    self.ready
                        .extend_from_slice(&self.input[body_start..body_end]);
                }
            } else {
                self.ready
                    .extend_from_slice(&self.input[start * 2..(start + self.step_out) * 2]);
            }

            self.prev_tail_start = Some(start + self.step_out);
            self.nominal_input_pos += self.step_out as f64 * self.ratio as f64;
            self.compact_input();
        }
    }

    fn choose_splice_start(&mut self, expected: usize, input_frames: usize) -> usize {
        let max_valid = input_frames.saturating_sub(self.sequence_len);
        let Some(prev_tail) = self.prev_tail_start else {
            return expected.min(max_valid);
        };
        if prev_tail + self.overlap_len > input_frames {
            return expected.min(max_valid);
        }

        // At unity ratio, once we're already inside the seek window, keep the exact natural
        // continuation so releasing from a stretch back to 1.0x never snaps.
        if (self.ratio - 1.0).abs() < 0.0005 && prev_tail.abs_diff(expected) <= self.seek_radius {
            return prev_tail;
        }

        let lo = expected.saturating_sub(self.seek_radius);
        let hi = (expected + self.seek_radius).min(max_valid);
        if lo >= hi {
            return lo.min(max_valid);
        }

        let blocks = self.overlap_len / 4;
        self.ref_4x_scratch.resize(blocks, 0.0);
        let mut ea_coarse = 1.0e-8f32;
        for b in 0..blocks {
            let i = (prev_tail + b * 4) * 2;
            let v = (self.input[i]
                + self.input[i + 1]
                + self.input[i + 2]
                + self.input[i + 3]
                + self.input[i + 4]
                + self.input[i + 5]
                + self.input[i + 6]
                + self.input[i + 7])
                * 0.125;
            self.ref_4x_scratch[b] = v;
            ea_coarse += v * v;
        }

        let inv_radius = 1.0 / (self.seek_radius as f32 + 1.0);
        let lo_b = lo / 4;
        let hi_b = (hi / 4).min(self.mono_4x.len().saturating_sub(blocks));
        let mut best_coarse = expected.clamp(lo, hi);
        let mut best_score = f32::NEG_INFINITY;
        for cb in lo_b..=hi_b {
            let cand_slice = &self.mono_4x[cb..cb + blocks];
            let mut dot = 0.0f32;
            let mut eb = 1.0e-8f32;
            for (&a, &b) in self.ref_4x_scratch.iter().zip(cand_slice.iter()) {
                dot += a * b;
                eb += b * b;
            }
            let c = cb * 4;
            let norm_dist = (c as f32 - expected as f32) * inv_radius;
            // Gentle quadratic pull toward `expected` encourages hopping across one clean
            // pitch cycle rather than clinging to `prev_tail` until slamming into `lo`/`hi`.
            let score = dot / (ea_coarse * eb).sqrt() - 0.12 * norm_dist * norm_dist;
            if score > best_score {
                best_score = score;
                best_coarse = c;
            }
        }

        let fine_lo = best_coarse.saturating_sub(6).max(lo);
        let fine_hi = (best_coarse + 6).min(hi);
        let mut ea_fine = 1.0e-8f32;
        for n in 0..self.overlap_len {
            let i = (prev_tail + n) * 2;
            let a = self.input[i] + self.input[i + 1];
            ea_fine += a * a;
        }
        let mut best = best_coarse.clamp(fine_lo, fine_hi);
        let mut best_fine = f32::NEG_INFINITY;
        for c in fine_lo..=fine_hi {
            let mut dot = 0.0f32;
            let mut eb = 1.0e-8f32;
            for n in 0..self.overlap_len {
                let ai = (prev_tail + n) * 2;
                let bi = (c + n) * 2;
                let a = self.input[ai] + self.input[ai + 1];
                let b = self.input[bi] + self.input[bi + 1];
                dot += a * b;
                eb += b * b;
            }
            let norm_dist = (c as f32 - expected as f32) * inv_radius;
            let score = dot / (ea_fine * eb).sqrt() - 0.12 * norm_dist * norm_dist;
            if score > best_fine {
                best_fine = score;
                best = c;
            }
        }
        best
    }

    fn compact_input(&mut self) {
        let min_keep_nominal =
            (self.nominal_input_pos.floor().max(0.0) as usize).saturating_sub(self.seek_radius);
        let min_keep_prev = self.prev_tail_start.unwrap_or(min_keep_nominal);
        let safe_drop = min_keep_nominal.min(min_keep_prev) & !3;
        if safe_drop >= self.sequence_len * 2 {
            self.input.drain(..safe_drop * 2);
            self.mono_4x.drain(..safe_drop / 4);
            self.nominal_input_pos -= safe_drop as f64;
            if let Some(prev) = self.prev_tail_start.as_mut() {
                *prev = prev.saturating_sub(safe_drop);
            }
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: [f32; 2],
    z2: [f32; 2],
}

impl Biquad {
    fn lowpass(fs: f32, freq: f32) -> Self {
        let q = std::f32::consts::FRAC_1_SQRT_2;
        let w0 = 2.0 * PI * (freq.clamp(20.0, fs * 0.45) / fs);
        let c = w0.cos();
        let alpha = w0.sin() / (2.0 * q);
        let a0 = 1.0 + alpha;
        Self {
            b0: ((1.0 - c) * 0.5) / a0,
            b1: (1.0 - c) / a0,
            b2: ((1.0 - c) * 0.5) / a0,
            a1: (-2.0 * c) / a0,
            a2: (1.0 - alpha) / a0,
            z1: [0.0; 2],
            z2: [0.0; 2],
        }
    }

    fn highpass(fs: f32, freq: f32) -> Self {
        let q = std::f32::consts::FRAC_1_SQRT_2;
        let w0 = 2.0 * PI * (freq.clamp(20.0, fs * 0.45) / fs);
        let c = w0.cos();
        let alpha = w0.sin() / (2.0 * q);
        let a0 = 1.0 + alpha;
        Self {
            b0: ((1.0 + c) * 0.5) / a0,
            b1: -(1.0 + c) / a0,
            b2: ((1.0 + c) * 0.5) / a0,
            a1: (-2.0 * c) / a0,
            a2: (1.0 - alpha) / a0,
            z1: [0.0; 2],
            z2: [0.0; 2],
        }
    }

    fn allpass(fs: f32, freq: f32) -> Self {
        let q = std::f32::consts::FRAC_1_SQRT_2;
        let w0 = 2.0 * PI * (freq.clamp(20.0, fs * 0.45) / fs);
        let c = w0.cos();
        let alpha = w0.sin() / (2.0 * q);
        let a0 = 1.0 + alpha;
        Self {
            b0: (1.0 - alpha) / a0,
            b1: (-2.0 * c) / a0,
            b2: (1.0 + alpha) / a0,
            a1: (-2.0 * c) / a0,
            a2: (1.0 - alpha) / a0,
            z1: [0.0; 2],
            z2: [0.0; 2],
        }
    }

    #[inline]
    fn process(&mut self, x: f32, ch: usize) -> f32 {
        // Transposed Direct Form II for numerical stability with f32 low-frequency poles.
        let y = self.b0 * x + self.z1[ch];
        self.z1[ch] = self.b1 * x - self.a1 * y + self.z2[ch];
        self.z2[ch] = self.b2 * x - self.a2 * y;
        y
    }

    fn reset(&mut self) {
        self.z1 = [0.0; 2];
        self.z2 = [0.0; 2];
    }
}

/// Phase-aligned 3-band Linkwitz-Riley (LR4, 24 dB/oct) crossover for one stereo deck.
struct ThreeBandLr4 {
    lp_lo: [Biquad; 2],
    hp_lo: [Biquad; 2],
    ap_lo_hi: Biquad,
    lp_hi: [Biquad; 2],
    hp_hi: [Biquad; 2],
}

impl ThreeBandLr4 {
    fn new(sample_rate: u32) -> Self {
        let fs = sample_rate.max(8_000) as f32;
        Self {
            lp_lo: [Biquad::lowpass(fs, 220.0); 2],
            hp_lo: [Biquad::highpass(fs, 220.0); 2],
            ap_lo_hi: Biquad::allpass(fs, 2_600.0),
            lp_hi: [Biquad::lowpass(fs, 2_600.0); 2],
            hp_hi: [Biquad::highpass(fs, 2_600.0); 2],
        }
    }

    #[inline]
    fn split(&mut self, x: f32, ch: usize) -> (f32, f32, f32) {
        let l1 = self.lp_lo[0].process(x, ch);
        let l2 = self.lp_lo[1].process(l1, ch);
        let low = self.ap_lo_hi.process(l2, ch);

        let r1 = self.hp_lo[0].process(x, ch);
        let rest = self.hp_lo[1].process(r1, ch);

        let m1 = self.lp_hi[0].process(rest, ch);
        let mid = self.lp_hi[1].process(m1, ch);

        let h1 = self.hp_hi[0].process(rest, ch);
        let high = self.hp_hi[1].process(h1, ch);
        (low, mid, high)
    }

    fn reset(&mut self) {
        for f in &mut self.lp_lo {
            f.reset();
        }
        for f in &mut self.hp_lo {
            f.reset();
        }
        self.ap_lo_hi.reset();
        for f in &mut self.lp_hi {
            f.reset();
        }
        for f in &mut self.hp_hi {
            f.reset();
        }
    }
}

/// Real-time 3-band DJ EQ transition mixer with bass swap, harmonic mid scoop,
/// loudness-match release, and soft-knee peak limiting.
pub struct DjCrossoverMixer {
    sample_rate: u32,
    deck_a: ThreeBandLr4,
    deck_b: ThreeBandLr4,
}

impl DjCrossoverMixer {
    pub fn new(sample_rate: u32) -> Self {
        let sr = sample_rate.max(8_000);
        Self {
            sample_rate: sr,
            deck_a: ThreeBandLr4::new(sr),
            deck_b: ThreeBandLr4::new(sr),
        }
    }

    pub fn reconfigure(&mut self, sample_rate: u32) {
        let sr = sample_rate.max(8_000);
        if self.sample_rate != sr {
            *self = Self::new(sr);
        }
    }

    pub fn reset(&mut self) {
        self.deck_a.reset();
        self.deck_b.reset();
    }

    /// Mixes `current` and `next` (same frame count) into `out` according to `plan`.
    pub fn mix_block(
        &mut self,
        current: &[f32],
        next: &[f32],
        progress_start: usize,
        total_frames: usize,
        plan: &TransitionPlan,
        out: &mut Vec<f32>,
    ) {
        let frames = current.len().min(next.len()) / 2;
        out.clear();
        out.reserve(frames * 2);
        let total = total_frames.max(1) as f32;
        let warmup_frames = (self.sample_rate as f32 * 0.012).max(1.0); // 12 ms dry->EQ crossfade

        // Evaluate smooth curves per 32-frame sub-block and linearly interpolate per sample.
        const SUB: usize = 32;
        let eval_gains = |p: f32| -> (f32, f32, f32, f32, f32, f32, f32) {
            let angle = p * std::f32::consts::FRAC_PI_2;
            let eq_a = angle.cos();
            let eq_b = angle.sin();
            let gain_b_t = smoothstep(0.45, 1.0, p);
            let gain_b = plan.incoming_gain_match * (1.0 - gain_b_t) + gain_b_t;
            let (low_a, low_b) = if plan.bass_swap {
                let swap = smoothstep(0.38, 0.62, p);
                let tail_a = 1.0 - smoothstep(0.62, 0.92, p);
                let lead_b = smoothstep(0.05, 0.35, p);
                (
                    (1.0 - swap) + swap * 0.05 * tail_a,
                    lead_b * 0.08 * (1.0 - swap) + swap,
                )
            } else {
                (eq_a, eq_b)
            };
            let scoop = 1.0 - plan.mid_scoop * (p * PI).sin();
            let mid_a = eq_a * scoop;
            let mid_b = eq_b * scoop;
            let hi_a = (1.0 - smoothstep(0.28, 0.92, p)) * 0.6 + eq_a * 0.4;
            let hi_b = smoothstep(0.06, 0.72, p) * 0.6 + eq_b * 0.4;
            (gain_b, low_a, low_b, mid_a, mid_b, hi_a, hi_b)
        };

        let mut frame = 0usize;
        while frame < frames {
            let end = (frame + SUB).min(frames);
            let len = (end - frame) as f32;
            let p0 = ((progress_start + frame) as f32 / total).clamp(0.0, 1.0);
            let p1 = ((progress_start + end) as f32 / total).clamp(0.0, 1.0);
            let g0 = eval_gains(p0);
            let g1 = eval_gains(p1);
            for k in 0..(end - frame) {
                let t = k as f32 / len;
                let lerp = |a: f32, b: f32| a + (b - a) * t;
                let gain_b = lerp(g0.0, g1.0);
                let low_a = lerp(g0.1, g1.1);
                let low_b = lerp(g0.2, g1.2);
                let mid_a = lerp(g0.3, g1.3);
                let mid_b = lerp(g0.4, g1.4);
                let hi_a = lerp(g0.5, g1.5);
                let hi_b = lerp(g0.6, g1.6);
                let abs_frame = (progress_start + frame + k) as f32;
                let wet_a = (abs_frame / warmup_frames).clamp(0.0, 1.0);
                let i = (frame + k) * 2;
                for ch in 0..2 {
                    let xa = current[i + ch];
                    let xb = next[i + ch] * gain_b;
                    let (la, ma, ha) = self.deck_a.split(xa, ch);
                    let (lb, mb, hb) = self.deck_b.split(xb, ch);
                    let out_a_eq = la * low_a + ma * mid_a + ha * hi_a;
                    let out_a = xa * (1.0 - wet_a) + out_a_eq * wet_a;
                    let out_b = lb * low_b + mb * mid_b + hb * hi_b;
                    out.push(soft_limit(out_a + out_b));
                }
            }
            frame = end;
        }
    }
}

#[inline]
pub fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0).max(1e-6)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Soft-knee peak limiter preventing hard clipping when two hot-mastered tracks sum.
#[inline]
pub fn soft_limit(x: f32) -> f32 {
    if !x.is_finite() {
        return 0.0;
    }
    let ax = x.abs();
    const KNEE: f32 = 0.90;
    if ax <= KNEE {
        x
    } else {
        x.signum() * (KNEE + (1.0 - KNEE) * ((ax - KNEE) / (1.0 - KNEE)).tanh())
    }
}

/// Computes the smoothed incoming WSOLA tempo ratio at normalized transition progress `p`:
/// locks strictly to `initial_ratio` during the beat-matched core (`0.0..0.68`), then glides
/// back to `1.0` so promoting the incoming track never creates a sudden tempo snap.
#[inline]
pub fn tempo_ratio_at_progress(initial_ratio: f32, p: f32) -> f32 {
    let release = smoothstep(0.68, 0.98, p);
    initial_ratio * (1.0 - release) + release
}

/// Computes outgoing vocal gain multiplier during stem-assisted AutoMix (`1.0 -> 0.10`).
#[inline]
pub fn outgoing_vocal_gain_at(p: f32) -> f32 {
    let drop = smoothstep(0.05, 0.55, p);
    1.0 - 0.90 * drop
}

/// Computes incoming vocal gain multiplier during stem-assisted AutoMix (`0.15 -> 1.0`).
#[inline]
pub fn incoming_vocal_gain_at(p: f32) -> f32 {
    let rise = smoothstep(0.38, 0.85, p);
    0.15 + 0.85 * rise
}

/// Equal-power mix for a transition window. Missing samples are treated as silence.
pub fn mix_equal_power(
    current: &[f32],
    next: &[f32],
    progress_start: usize,
    total_frames: usize,
) -> Vec<f32> {
    let frames = current.len().max(next.len()) / 2;
    let mut out = vec![0.0f32; frames * 2];
    let total = total_frames.max(1) as f32;
    for frame in 0..frames {
        let p = ((progress_start + frame) as f32 / total).clamp(0.0, 1.0);
        let angle = p * std::f32::consts::FRAC_PI_2;
        let a = angle.cos();
        let b = angle.sin();
        let i = frame * 2;
        if i + 1 < current.len() {
            out[i] += current[i] * a;
            out[i + 1] += current[i + 1] * a;
        }
        if i + 1 < next.len() {
            out[i] += next[i] * b;
            out[i + 1] += next[i + 1] * b;
        }
        out[i] = soft_limit(out[i]);
        out[i + 1] = soft_limit(out[i + 1]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transition::mel::compute_beat_this_logmel;

    #[test]
    fn beat_grid_is_monotonic_and_rate_aware() {
        let analysis = TrackAnalysis {
            bpm: Some(120.0),
            beat_period_ms: Some(500.0),
            beats_ms: vec![100.0, 600.0, 1100.0],
            downbeats_ms: vec![100.0],
            ..TrackAnalysis::default()
        };
        assert_eq!(next_beat_frame(4_410, 44_100, &analysis), 4_410);
        assert_eq!(next_beat_frame(4_800, 48_000, &analysis), 4_800);
        assert_eq!(next_beat_frame(26_460, 44_100, &analysis), 26_460);
        assert_eq!(next_beat_frame(27_000, 44_100, &analysis), 48_510);
        assert!((analysis.next_downbeat_ms(500.0).unwrap() - 2100.0).abs() < 1e-3);
    }

    #[test]
    fn fit_beat_grid_recovers_exact_bpm_from_quantized_50fps_beats() {
        let true_bpm = 128.0_f64;
        let period_ms = 60_000.0 / true_bpm;
        let beats: Vec<f64> = (0..32)
            .map(|i| ((i as f64 * period_ms) / 20.0).round() * 20.0)
            .collect();
        let dbs: Vec<f64> = beats.iter().step_by(4).copied().collect();
        let grid = fit_beat_grid_from_times(&beats, &dbs, 0.9);
        let est = grid.bpm.expect("expected BPM");
        assert!(
            (est as f64 - true_bpm).abs() < 0.25,
            "expected ~128 BPM, got {est}"
        );
        assert_eq!(grid.beats_per_bar, 4);
        assert!(grid.confidence > 0.7);
    }

    #[test]
    fn camelot_wheel_and_skey_mapping_match_music_theory() {
        let c_maj = MusicalKey::from_skey_index(3).unwrap();
        let a_min = MusicalKey::from_skey_index(22).unwrap();
        let g_maj = MusicalKey::from_skey_index(10).unwrap();
        let f_sharp_maj = MusicalKey::from_skey_index(9).unwrap();
        assert_eq!(c_maj.camelot_code(), "8B");
        assert_eq!(a_min.camelot_code(), "8A");
        assert_eq!(g_maj.camelot_code(), "9B");
        assert_eq!(camelot_compatibility(c_maj, c_maj), HarmonicMatch::Perfect);
        assert_eq!(camelot_compatibility(c_maj, a_min), HarmonicMatch::Harmonic);
        assert_eq!(camelot_compatibility(c_maj, g_maj), HarmonicMatch::Harmonic);
        assert_eq!(
            camelot_compatibility(c_maj, f_sharp_maj),
            HarmonicMatch::Clash
        );
    }

    #[test]
    fn tempo_matching_supports_half_and_double_time() {
        assert!((match_tempo_ratio(128.0, 124.0).unwrap() - 128.0 / 124.0).abs() < 1e-4);
        assert!((match_tempo_ratio(140.0, 72.0).unwrap() - 140.0 / 144.0).abs() < 1e-4);
        assert!((match_tempo_ratio(68.0, 132.0).unwrap() - 68.0 / 66.0).abs() < 1e-4);
        assert!(match_tempo_ratio(90.0, 128.0).is_none());
    }

    #[test]
    fn streaming_wsola_tracks_exact_ratio_without_drift_and_bounds_memory() {
        let sr = 48_000u32;
        let in_frames = sr as usize * 3;
        let input: Vec<f32> = (0..in_frames)
            .map(|i| (2.0 * PI * 220.0 * i as f32 / sr as f32).sin() * 0.6)
            .flat_map(|v| [v, v])
            .collect();
        let ratio = 1.05f32;
        let mut stretcher = StreamingWsola::new(sr);
        stretcher.set_ratio(ratio);
        let mut output = Vec::new();
        for chunk in input.chunks(512 * 2) {
            stretcher.push_stereo(chunk);
            stretcher.pull_stereo(1024, &mut output);
        }
        stretcher.flush();
        let rem = stretcher.available_frames();
        stretcher.pull_stereo(rem, &mut output);

        let out_frames = output.len() / 2;
        let expected_frames = (in_frames as f32 / ratio) as usize;
        assert!(
            out_frames.abs_diff(expected_frames) < 4096,
            "expected ~{expected_frames} frames, got {out_frames}"
        );
        // Check adjacent-sample smoothness (no wall-clamp hard clicks/discontinuities).
        let max_step = output
            .chunks_exact(2)
            .map(|c| c[0])
            .collect::<Vec<_>>()
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0f32, f32::max);
        assert!(max_step < 0.08, "unexpected WSOLA click/step: {max_step}");
        assert!(output.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
        // Input buffer must have been compacted instead of retaining all 3 seconds.
        assert!(stretcher.input.len() < in_frames * 2);
    }

    #[test]
    fn stretch_changes_duration_without_empty_output() {
        let input: Vec<f32> = (0..24_000)
            .map(|i| (i as f32 * 0.02).sin() * 0.5)
            .flat_map(|v| [v, v])
            .collect();
        let output = time_stretch_stereo(&input, 48_000, 1.05);
        assert!(!output.is_empty());
        assert!(output.len() < input.len());
    }

    #[test]
    fn three_band_lr4_sums_flat_across_crossover_frequencies() {
        let sr = 48_000u32;
        for freq in [60.0f32, 220.0, 900.0, 2_600.0, 9_000.0] {
            let mut xover = ThreeBandLr4::new(sr);
            let mut in_sq = 0.0f64;
            let mut out_sq = 0.0f64;
            for i in 0..56_000 {
                let x = (2.0 * PI * freq * i as f32 / sr as f32).sin() * 0.5;
                let (l, m, h) = xover.split(x, 0);
                let y = l + m + h;
                if i >= 8_000 {
                    in_sq += (x * x) as f64;
                    out_sq += (y * y) as f64;
                }
            }
            let gain = (out_sq / in_sq).sqrt();
            assert!(
                (gain - 1.0).abs() < 0.005,
                "LR4 sum not flat at {freq} Hz: gain={gain:.4}"
            );
        }
    }

    #[test]
    fn logmel_matches_beat_this_onnx_frontend_golden_values() {
        let sig: Vec<f32> = (0..2205)
            .map(|i| (i as f32 * 0.1).sin() * 0.5 + (i as f32 * 0.037).cos() * 0.3)
            .collect();
        let (mel, frames) = compute_beat_this_logmel(&sig);
        assert_eq!(frames, 6);
        let ref_f0 = [5.923635f32, 5.927701, 7.505105, 7.989363, 7.226248, 6.22984];
        for (i, &expected) in ref_f0.iter().enumerate() {
            assert!(
                (mel[i] - expected).abs() < 5e-4,
                "frame 0 band {i}: got {}, expected {expected}",
                mel[i]
            );
        }
        let ref_f2_20 = [
            0.785634f32,
            0.623135,
            0.498227,
            0.411111,
            0.345996,
            0.258633,
        ];
        for (i, &expected) in ref_f2_20.iter().enumerate() {
            let got = mel[2 * 128 + 20 + i];
            assert!(
                (got - expected).abs() < 5e-4,
                "frame 2 band {}: got {got}, expected {expected}",
                20 + i
            );
        }
        let mean = mel.iter().sum::<f32>() / mel.len() as f32;
        let max = mel.iter().copied().fold(0.0f32, f32::max);
        assert!((mean - 1.932858).abs() < 5e-4, "mean={mean}");
        assert!((max - 8.193523).abs() < 5e-4, "max={max}");
    }

    #[test]
    fn equal_power_mix_has_both_endpoints_and_soft_limits() {
        let current = vec![1.0; 20];
        let next = vec![0.5; 20];
        let out = mix_equal_power(&current, &next, 0, 10);
        assert!(out[0] > 0.9);
        assert!(out[18] > 0.4);
        assert!(soft_limit(5.0) <= 1.0);
        assert!(soft_limit(-5.0) >= -1.0);
        assert_eq!(soft_limit(f32::NAN), 0.0);
    }

    #[test]
    fn plan_transition_shortens_on_clash_and_avoids_incoming_vocals() {
        let cur = TrackAnalysis {
            bpm: Some(128.0),
            beat_period_ms: Some(60_000.0 / 128.0),
            beats_per_bar: 4,
            beats_ms: (0..40).map(|i| 160_000.0 + i as f64 * 468.75).collect(),
            downbeats_ms: (0..10).map(|i| 160_000.0 + i as f64 * 1875.0).collect(),
            bpm_confidence: 0.9,
            key: MusicalKey::from_skey_index(3), // C Maj (8B)
            key_confidence: 0.9,
            ..TrackAnalysis::default()
        };
        let next_harmonic = TrackAnalysis {
            bpm: Some(126.0),
            beat_period_ms: Some(60_000.0 / 126.0),
            beats_per_bar: 4,
            beats_ms: (0..40).map(|i| i as f64 * 476.19).collect(),
            downbeats_ms: (0..10).map(|i| i as f64 * 1904.76).collect(),
            bpm_confidence: 0.9,
            key: MusicalKey::from_skey_index(22), // A min (8A)
            key_confidence: 0.9,
            first_vocal_ms: Some(10_000.0),
            ..TrackAnalysis::default()
        };
        let mut next_clash = next_harmonic.clone();
        next_clash.key = MusicalKey::from_skey_index(9); // F# Maj (2B)

        let p_harm = plan_transition(
            &cur,
            &next_harmonic,
            180_000,
            165_000,
            200_000,
            false,
            false,
        );
        let p_clash = plan_transition(&cur, &next_clash, 180_000, 165_000, 200_000, false, false);
        assert!(p_harm.beat_matched);
        assert_eq!(p_harm.harmonic_match, HarmonicMatch::Harmonic);
        assert_eq!(p_clash.harmonic_match, HarmonicMatch::Clash);
        assert!(p_clash.duration_ms < p_harm.duration_ms);
        assert!(p_clash.mid_scoop > p_harm.mid_scoop);
    }

    #[test]
    fn onnx_models_run_end_to_end_when_runtime_and_assets_present() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let bt_path = root.join("app/src/main/assets/automix/beat-this-small0-int8.onnx");
        let sk_path = root.join("app/src/main/assets/automix/skey.onnx");
        let br_path = root.join("app/src/main/assets/sing/mss-model.onnx");
        if !bt_path.is_file() || !sk_path.is_file() || std::env::var_os("ORT_DYLIB_PATH").is_none()
        {
            return;
        }
        let bt_bytes = std::fs::read(&bt_path).unwrap();
        let sk_bytes = std::fs::read(&sk_path).unwrap();
        let br_bytes = std::fs::read(&br_path).ok();
        let mut analyzer = models::AutoMixAnalyzer::new(AutoMixModelLoaders {
            beat_this: Some(std::sync::Arc::new(move || Ok(bt_bytes.clone()))),
            skey: Some(std::sync::Arc::new(move || Ok(sk_bytes.clone()))),
            breeze: br_bytes
                .map(|b| std::sync::Arc::new(move || Ok(b.clone())) as ModelBytesLoader),
        });

        // 14 s synthetic 128 BPM C-major 4/4 groove (kick + snare backbeat + chord) at 44.1 kHz.
        let sr = 44_100u32;
        let frames = sr as usize * 14;
        let beat_s = 60.0 / 128.0;
        let mut stereo = vec![0.0f32; frames * 2];
        let mut lcg = 0x1234_5678u64;
        let mut next_noise = || -> f32 {
            lcg = lcg.wrapping_mul(6364136223846793005).wrapping_add(1);
            ((lcg >> 33) as f32 / (u32::MAX >> 1) as f32) * 2.0 - 1.0
        };
        let mut bi = 0usize;
        while (bi as f64) * beat_s < 13.8 {
            let p = ((bi as f64) * beat_s * sr as f64) as usize;
            let klen = (0.16 * sr as f64) as usize;
            let mut phase = 0.0f32;
            for k in 0..klen.min(frames - p) {
                let kt = k as f32 / sr as f32;
                let freq = 50.0 + 110.0 * (-kt * 28.0).exp();
                phase += 2.0 * PI * freq / sr as f32;
                let amp = if bi % 4 == 0 { 0.85 } else { 0.65 };
                let s = amp * phase.sin() * (-kt * 14.0).exp();
                stereo[(p + k) * 2] += s;
                stereo[(p + k) * 2 + 1] += s;
            }
            if bi % 4 == 1 || bi % 4 == 3 {
                let slen = (0.13 * sr as f64) as usize;
                for k in 0..slen.min(frames - p) {
                    let st = k as f32 / sr as f32;
                    let s = 0.35 * next_noise() * (-st * 22.0).exp();
                    stereo[(p + k) * 2] += s;
                    stereo[(p + k) * 2 + 1] += s;
                }
            }
            if bi % 4 == 0 {
                let clen = (beat_s * 3.8 * sr as f64) as usize;
                for k in 0..clen.min(frames - p) {
                    let ct = k as f32 / sr as f32;
                    let env = (ct / 0.03).min(1.0) * (-ct * 0.7).exp();
                    let s = 0.14
                        * env
                        * ((2.0 * PI * 261.63 * ct).sin()
                            + (2.0 * PI * 329.63 * ct).sin()
                            + (2.0 * PI * 392.00 * ct).sin()
                            + (2.0 * PI * 130.81 * ct).sin());
                    stereo[(p + k) * 2] += s;
                    stereo[(p + k) * 2 + 1] += s;
                }
            }
            bi += 1;
        }
        let peak = stereo.iter().fold(0.0f32, |a, &v| a.max(v.abs())).max(1e-6);
        for s in &mut stereo {
            *s /= peak;
        }

        let res = analyzer.analyze_stereo_intro(&stereo, sr, true);
        assert_eq!(res.analysis.backend, AnalysisBackend::OnnxFull);
        let bpm = res.analysis.bpm.expect("Beat This! should detect BPM");
        assert!((bpm - 128.0).abs() < 1.0, "expected ~128 BPM, got {bpm}");
        let key = res.analysis.key.expect("S-KEY should detect key");
        assert_eq!(
            key.camelot_code(),
            "8B",
            "expected C Maj (8B), got {}",
            key.name()
        );
        assert_eq!(res.vocals_pcm.len(), stereo.len());
    }

    #[test]
    fn wsola_drain_to_raw_is_click_free_at_unity_ratio() {
        let sr = 48_000u32;
        let frames = 12_000usize;
        let input: Vec<f32> = (0..frames)
            .map(|i| (2.0 * PI * 330.0 * i as f32 / sr as f32).sin() * 0.5)
            .flat_map(|v| [v, v])
            .collect();
        let mut wsola = StreamingWsola::new(sr);
        wsola.set_ratio(1.0);
        let mut out = Vec::new();
        for chunk in input.chunks(1024 * 2) {
            wsola.push_stereo(chunk);
            let avail = wsola.available_frames();
            wsola.pull_stereo(avail, &mut out);
        }
        wsola.drain_to_raw(&mut out);
        assert_eq!(out.len(), input.len());
        let max_err = out
            .iter()
            .zip(input.iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(
            max_err < 1e-6,
            "expected exact unity handoff, max_err={max_err}"
        );
    }

    #[test]
    fn dj_mixer_swaps_bass_cleanly_across_midpoint() {
        let sr = 48_000u32;
        let total = 48_000usize;
        let plan = TransitionPlan {
            style: TransitionStyle::BeatMatch,
            cue_out_ms: 0.0,
            cue_in_ms: 0.0,
            duration_ms: 1000.0,
            initial_tempo_ratio: 1.0,
            incoming_gain_match: 1.0,
            mid_scoop: 0.1,
            bass_swap: true,
            duck_outgoing_vocals: false,
            duck_incoming_vocals: false,
            beat_matched: true,
            harmonic_match: HarmonicMatch::Harmonic,
        };
        let bass_a: Vec<f32> = (0..total)
            .map(|i| (2.0 * PI * 65.0 * i as f32 / sr as f32).sin() * 0.6)
            .flat_map(|v| [v, v])
            .collect();
        let silence = vec![0.0f32; total * 2];
        let mut mixer = DjCrossoverMixer::new(sr);
        let mut out = Vec::new();
        mixer.mix_block(&bass_a, &silence, 0, total, &plan, &mut out);
        let rms = |lo: usize, hi: usize| -> f32 {
            let s: f32 = (lo..hi).map(|f| out[f * 2].powi(2)).sum();
            (s / (hi - lo) as f32).sqrt()
        };
        let early = rms(4_000, 12_000);
        let late = rms(34_000, 44_000);
        assert!(
            early > 0.35,
            "expected outgoing bass strong early, got {early}"
        );
        assert!(
            late < 0.03,
            "expected outgoing bass cut after swap, got {late}"
        );
    }

    #[test]
    fn dsp_fallback_detects_tempo_and_key_without_onnx() {
        let sr = ANALYSIS_SAMPLE_RATE;
        let frames = sr as usize * 14;
        let beat_s = 60.0 / 120.0;
        let mut mono = vec![0.0f32; frames];
        let mut bi = 0usize;
        while (bi as f64) * beat_s < 13.8 {
            let p = ((bi as f64) * beat_s * sr as f64) as usize;
            let klen = (0.14 * sr as f64) as usize;
            let mut phase = 0.0f32;
            for k in 0..klen.min(frames - p) {
                let kt = k as f32 / sr as f32;
                let freq = 55.0 + 115.0 * (-kt * 28.0).exp();
                phase += 2.0 * PI * freq / sr as f32;
                mono[p + k] += 0.8 * phase.sin() * (-kt * 16.0).exp();
            }
            if bi % 4 == 0 {
                let clen = (beat_s * 3.8 * sr as f64) as usize;
                for k in 0..clen.min(frames - p) {
                    let ct = k as f32 / sr as f32;
                    mono[p + k] += 0.14
                        * ((2.0 * PI * 261.63 * ct).sin()
                            + (2.0 * PI * 329.63 * ct).sin()
                            + (2.0 * PI * 392.00 * ct).sin());
                }
            }
            bi += 1;
        }
        let analysis = analyze_track_dsp(&mono, sr, 0.0);
        let bpm = analysis.bpm.expect("DSP fallback should detect BPM");
        assert!(
            match_tempo_ratio(120.0, bpm).is_some(),
            "expected BPM matching 120, got {bpm}"
        );
        let key = analysis.key.expect("DSP fallback should detect key");
        assert_eq!(
            key.camelot_code(),
            "8B",
            "expected C Maj (8B), got {}",
            key.name()
        );
    }
}
