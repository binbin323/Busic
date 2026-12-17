//! Lightweight ONNX-backed AutoMix analyzers with graceful pure-Rust DSP fallback.
//!
//! Three small, MIT/bundled models cooperate on the background analysis worker:
//! 1. **Beat This! (`small0`, QUInt8, ~4.06 MB)** — beat & downbeat tracking without DBN.
//! 2. **S-KEY (Deezer, FP32, 338 KB)** — 24-class major/minor key & Camelot detection.
//! 3. **Breeze FourStem (`mss-model.onnx`, already bundled)** — vocal/instrumental stem
//!    separation for vocal-entry/exit cueing, cleaner S-KEY input, and stem vocal ducking.

use std::borrow::Cow;
use std::time::Instant;

use ort::session::builder::GraphOptimizationLevel;
use ort::session::{Session, SessionInputValue};
use ort::value::{TensorElementType, TensorRef, ValueType};

use crate::breeze::model::{BreezeModel, ort_environment};
use crate::breeze::resampler::BreezeStemStream;
use crate::breeze::stft::BreezeStft;

use super::mel::{
    ANALYSIS_SAMPLE_RATE, MAX_BEAT_THIS_FRAMES, MEL_BANDS, compute_beat_this_logmel,
    resample_mono_sinc, stereo_to_mono_22k,
};
use super::{
    AnalysisBackend, AutoMixModelLoaders, MusicalKey, TrackAnalysis, analyze_track_dsp,
    compute_loudness_and_active_bounds, fit_beat_grid_from_times,
};

const MAX_BEAT_THIS_SAMPLES: usize = ANALYSIS_SAMPLE_RATE as usize * 28;
const MAX_SKEY_SAMPLES: usize = ANALYSIS_SAMPLE_RATE as usize * 28;
const MIN_SKEY_SAMPLES: usize = ANALYSIS_SAMPLE_RATE as usize * 2;
/// Maximum duration of incoming audio scanned by Breeze in the background preload worker.
const MAX_BREEZE_SCAN_SECS: usize = 16;
/// If Breeze runs faster than this RTF (elapsed / audio_duration), live outgoing vocal
/// ducking is considered safe without risking audio underruns.
pub const SAFE_LIVE_BREEZE_RTF: f32 = 0.35;

fn build_cpu_session(model_bytes: &[u8], max_threads: usize) -> Result<Session, String> {
    let env = ort_environment()?;
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(2)
        .clamp(1, max_threads);

    let mut builder = Session::builder(env)
        .map_err(|e| format!("Session::builder failed: {e}"))?
        .with_intra_threads(threads)
        .unwrap_or_else(|e| e.recover())
        .with_inter_threads(1)
        .unwrap_or_else(|e| e.recover())
        .with_optimization_level(GraphOptimizationLevel::All)
        .unwrap_or_else(|e| e.recover())
        .with_config_entry("session.intra_op.allow_spinning", "0")
        .unwrap_or_else(|e| e.recover());

    builder
        .commit_from_memory(model_bytes)
        .map_err(|e| format!("Failed to commit ONNX model from memory: {e}"))
}

fn verify_float_input(session: &Session, name: &str, expected_rank: usize) -> Result<(), String> {
    let outlet = session
        .inputs()
        .iter()
        .find(|o| o.name() == name)
        .ok_or_else(|| format!("Missing ONNX input tensor `{name}`"))?;
    match outlet.dtype() {
        ValueType::Tensor { ty, shape, .. } => {
            if *ty != TensorElementType::Float32 {
                return Err(format!("Expected Float32 input `{name}`, got {ty:?}"));
            }
            if shape.len() != expected_rank {
                return Err(format!(
                    "Expected rank-{expected_rank} input `{name}`, got shape {shape:?}"
                ));
            }
            Ok(())
        }
        other => Err(format!("Expected Tensor input `{name}`, got {other:?}")),
    }
}

/// Beat This! (`small0`) ONNX runner producing sub-frame beat and downbeat timestamps (ms).
pub struct BeatThisModel {
    session: Session,
}

impl BeatThisModel {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        let session = build_cpu_session(bytes, 2)?;
        verify_float_input(&session, "mel", 3)?;
        Ok(Self { session })
    }

    pub fn predict(&mut self, mono_22k: &[f32]) -> Result<BeatThisPrediction, String> {
        let slice = if mono_22k.len() > MAX_BEAT_THIS_SAMPLES {
            &mono_22k[..MAX_BEAT_THIS_SAMPLES]
        } else {
            mono_22k
        };
        let (mel, frames) = compute_beat_this_logmel(slice);
        if frames < 50 || frames > MAX_BEAT_THIS_FRAMES {
            return Err(format!("Audio too short for Beat This! ({frames} frames)"));
        }

        let shape = [1usize, frames, MEL_BANDS];
        let tensor = TensorRef::from_array_view((shape.as_slice(), mel.as_slice()))
            .map_err(|e| format!("Failed to wrap mel tensor: {e}"))?;
        let feed = vec![(Cow::Borrowed("mel"), SessionInputValue::from(tensor))];
        let outputs = self
            .session
            .run(feed)
            .map_err(|e| format!("Beat This! inference failed: {e}"))?;

        let beat_val = outputs
            .get("beat_logits")
            .ok_or_else(|| "Missing `beat_logits` output".to_string())?;
        let (_, beat_logits) = beat_val
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("Failed to extract `beat_logits`: {e}"))?;

        let db_val = outputs
            .get("downbeat_logits")
            .ok_or_else(|| "Missing `downbeat_logits` output".to_string())?;
        let (_, downbeat_logits) = db_val
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("Failed to extract `downbeat_logits`: {e}"))?;

        if beat_logits.len() < frames || downbeat_logits.len() < frames {
            return Err("Beat This! output shorter than input frame count".to_string());
        }

        let raw_beats = pick_subframe_peaks(&beat_logits[..frames]);
        let raw_downbeats = pick_subframe_peaks(&downbeat_logits[..frames]);
        let beats_ms: Vec<f64> = raw_beats.iter().map(|(t, _)| *t).collect();
        let mean_prob = if raw_beats.is_empty() {
            0.0
        } else {
            let sum: f32 = raw_beats.iter().map(|(_, p)| *p).sum();
            sum / raw_beats.len() as f32
        };

        // Snap each detected downbeat to the nearest beat (matching Beat This! `postp_minimal`).
        let mut downbeats_ms: Vec<f64> = Vec::with_capacity(raw_downbeats.len());
        if !beats_ms.is_empty() {
            for (dt, _) in &raw_downbeats {
                if let Some(&nearest) = beats_ms.iter().min_by(|a, b| {
                    (*a - *dt)
                        .abs()
                        .partial_cmp(&(*b - *dt).abs())
                        .unwrap_or(std::cmp::Ordering::Equal)
                }) {
                    if (nearest - *dt).abs() <= 120.0
                        && downbeats_ms
                            .last()
                            .is_none_or(|prev| (nearest - *prev).abs() > 1.0)
                    {
                        downbeats_ms.push(nearest);
                    }
                }
            }
        }

        Ok(BeatThisPrediction {
            beats_ms,
            downbeats_ms,
            mean_peak_prob: mean_prob,
        })
    }
}

pub struct BeatThisPrediction {
    pub beats_ms: Vec<f64>,
    pub downbeats_ms: Vec<f64>,
    pub mean_peak_prob: f32,
}

/// Minimal postprocessing matching `CPJKU/beat_this` (`max_pool1d` radius 3 = ±70 ms,
/// threshold `logit > 0`), augmented with parabolic interpolation for sub-frame precision.
fn pick_subframe_peaks(logits: &[f32]) -> Vec<(f64, f32)> {
    let n = logits.len();
    let mut peaks = Vec::new();
    let mut last_idx: Option<usize> = None;

    for i in 0..n {
        let val = logits[i];
        if !val.is_finite() || val <= 0.0 {
            continue;
        }
        let lo = i.saturating_sub(3);
        let hi = (i + 3).min(n - 1);
        let mut is_max = true;
        for &neighbor in &logits[lo..=hi] {
            if neighbor > val {
                is_max = false;
                break;
            }
        }
        if !is_max {
            continue;
        }
        if last_idx.is_some_and(|prev| i - prev <= 1) {
            continue;
        }
        last_idx = Some(i);

        let delta = if i > 0 && i + 1 < n {
            let y0 = logits[i - 1];
            let y2 = logits[i + 1];
            let denom = y0 - 2.0 * val + y2;
            if denom < -1e-5 {
                (0.5 * (y0 - y2) / denom).clamp(-0.5, 0.5) as f64
            } else {
                0.0
            }
        } else {
            0.0
        };
        // Exact 50 fps (`hop = 441 / 22050 = 0.02 s = 20 ms`).
        let time_ms = (i as f64 + delta).max(0.0) * 20.0;
        let prob = 1.0 / (1.0 + (-val).exp());
        peaks.push((time_ms, prob));
    }
    peaks
}

/// Deezer S-KEY ONNX runner (harmonic VQT + ChromaNet, 24 major/minor classes).
pub struct SKeyModel {
    session: Session,
}

impl SKeyModel {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        let session = build_cpu_session(bytes, 2)?;
        verify_float_input(&session, "audio", 2)?;
        Ok(Self { session })
    }

    pub fn predict(&mut self, mono_22k: &[f32]) -> Result<Option<(MusicalKey, f32)>, String> {
        let slice = if mono_22k.len() > MAX_SKEY_SAMPLES {
            &mono_22k[..MAX_SKEY_SAMPLES]
        } else {
            mono_22k
        };
        if slice.len() < MIN_SKEY_SAMPLES {
            return Ok(None);
        }
        let peak = slice.iter().fold(0.0f32, |acc, &v| acc.max(v.abs()));
        if !peak.is_finite() || peak < 1e-4 {
            return Ok(None);
        }
        let inv_peak = 1.0 / peak;
        let normalized: Vec<f32> = slice.iter().map(|&v| v * inv_peak).collect();
        let shape = [1usize, normalized.len()];
        let tensor = TensorRef::from_array_view((shape.as_slice(), normalized.as_slice()))
            .map_err(|e| format!("Failed to wrap S-KEY audio tensor: {e}"))?;
        let feed = vec![(Cow::Borrowed("audio"), SessionInputValue::from(tensor))];
        let outputs = self
            .session
            .run(feed)
            .map_err(|e| format!("S-KEY inference failed: {e}"))?;

        let probs_val = outputs
            .get("probs")
            .ok_or_else(|| "Missing `probs` output from S-KEY".to_string())?;
        let (_, probs) = probs_val
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("Failed to extract S-KEY `probs`: {e}"))?;
        if probs.len() < 24 {
            return Err(format!("Unexpected S-KEY output length: {}", probs.len()));
        }

        let mut best_idx = 0usize;
        let mut best = f32::NEG_INFINITY;
        let mut second = f32::NEG_INFINITY;
        for (i, &p) in probs[..24].iter().enumerate() {
            if p > best {
                second = best;
                best = p;
                best_idx = i;
            } else if p > second {
                second = p;
            }
        }
        // S-KEY applies a double-softmax internally (winner typically 0.05..0.10, floor 1/24=0.0417).
        let margin = (best - second).max(0.0);
        if margin < 0.002 {
            return Ok(None);
        }
        let confidence = (margin / 0.035).clamp(0.0, 1.0);
        Ok(MusicalKey::from_skey_index(best_idx).map(|k| (k, confidence)))
    }
}

pub struct BreezeScanResult {
    /// Time-aligned stereo vocals at the input's native sample rate (populated only if requested).
    pub vocals_pcm: Vec<f32>,
    /// Downmixed 22,050 Hz instrumental stem (`dry - vocals`) for cleaner S-KEY key detection.
    pub instrumental_mono_22k: Vec<f32>,
    pub first_vocal_ms: Option<f64>,
    pub last_vocal_ms: Option<f64>,
    /// Measured real-time factor (`elapsed / audio_duration`).
    pub rtf: f32,
}

/// Runs the already-bundled Breeze FourStem model offline over a bounded stereo excerpt
/// to extract vocal activity boundaries, an instrumental mono mix for S-KEY, and optionally
/// a pre-separated stereo vocal buffer for incoming-track vocal ducking.
pub fn scan_with_breeze(
    model: &mut BreezeModel,
    stereo: &[f32],
    sample_rate: u32,
    capture_vocals: bool,
) -> Result<BreezeScanResult, String> {
    if sample_rate < 8_000 || stereo.len() < 4096 {
        return Err("Excerpt too short or unsupported sample rate for Breeze scan".to_string());
    }
    let max_samples = (sample_rate as usize) * 2 * MAX_BREEZE_SCAN_SECS;
    let slice = &stereo[..stereo.len().min(max_samples) & !1];
    let total_frames = slice.len() / 2;
    let started = Instant::now();

    let mut stream = BreezeStemStream::new(sample_rate as usize, model);
    let mut vocals_pcm = if capture_vocals {
        Vec::with_capacity(slice.len())
    } else {
        Vec::new()
    };
    let mut inst_mono = Vec::with_capacity(total_frames);
    let mut vocal_mono_sq = Vec::new();
    let mut inst_mono_sq = Vec::new();

    let env_hop = (sample_rate as usize / 20).max(1); // 50 ms envelope frames
    let mut env_acc_v = 0.0f64;
    let mut env_acc_i = 0.0f64;
    let mut env_count = 0usize;

    let mut append_ready =
        |blk_samples: &[f32], blk_written: usize, blk_phase: i32, vocals: &[f32]| {
            let mut position = blk_phase as i64;
            let rate_i64 = sample_rate as i64;
            for f in 0..blk_written {
                let v_idx = ((position / rate_i64) as usize) * 2;
                let frac = (position % rate_i64) as f32 / sample_rate as f32;
                let vl = vocals[v_idx] + (vocals[v_idx + 2] - vocals[v_idx]) * frac;
                let vr = vocals[v_idx + 1] + (vocals[v_idx + 3] - vocals[v_idx + 1]) * frac;
                let dl = blk_samples[f * 2];
                let dr = blk_samples[f * 2 + 1];
                let il = dl - vl;
                let ir = dr - vr;
                if capture_vocals {
                    vocals_pcm.push(vl);
                    vocals_pcm.push(vr);
                }
                let vm = (vl + vr) * 0.5;
                let im = (il + ir) * 0.5;
                inst_mono.push(im);
                env_acc_v += (vm * vm) as f64;
                env_acc_i += (im * im) as f64;
                env_count += 1;
                if env_count >= env_hop {
                    vocal_mono_sq.push((env_acc_v / env_count as f64).sqrt() as f32);
                    inst_mono_sq.push((env_acc_i / env_count as f64).sqrt() as f32);
                    env_acc_v = 0.0;
                    env_acc_i = 0.0;
                    env_count = 0;
                }
                position += BreezeStft::SAMPLE_RATE as i64;
            }
        };

    let mut offset = 0usize;
    while offset < total_frames {
        let block_full = {
            let blk = stream.input_mut();
            let need = blk.frames.saturating_sub(blk.written);
            let count = need.min(total_frames - offset);
            blk.samples[blk.written * 2..(blk.written + count) * 2]
                .copy_from_slice(&slice[offset * 2..(offset + count) * 2]);
            blk.written += count;
            offset += count;
            blk.written >= blk.frames
        };
        if block_full {
            if let Some(slot) = stream.finish_block(model)? {
                let blk = stream.block(slot);
                append_ready(&blk.samples, blk.written, blk.phase, &stream.vocals);
            }
        }
    }
    while stream.buffered_frames() > 0 {
        if let Some(slot) = stream.finish_block(model)? {
            let blk = stream.block(slot);
            if blk.written > 0 {
                append_ready(&blk.samples, blk.written, blk.phase, &stream.vocals);
            }
        }
    }
    if env_count > 0 {
        vocal_mono_sq.push((env_acc_v / env_count as f64).sqrt() as f32);
        inst_mono_sq.push((env_acc_i / env_count as f64).sqrt() as f32);
    }

    let (first_vocal_ms, last_vocal_ms) = detect_vocal_span(&vocal_mono_sq, &inst_mono_sq, 50.0);
    let audio_secs = (total_frames as f32 / sample_rate as f32).max(0.05);
    let rtf = started.elapsed().as_secs_f32() / audio_secs;
    let instrumental_mono_22k = resample_mono_sinc(&inst_mono, sample_rate, ANALYSIS_SAMPLE_RATE);

    Ok(BreezeScanResult {
        vocals_pcm,
        instrumental_mono_22k,
        first_vocal_ms,
        last_vocal_ms,
        rtf,
    })
}

fn detect_vocal_span(
    vocal_rms: &[f32],
    inst_rms: &[f32],
    frame_ms: f64,
) -> (Option<f64>, Option<f64>) {
    let n = vocal_rms.len().min(inst_rms.len());
    if n < 6 {
        return (None, None);
    }
    let peak_mix = vocal_rms
        .iter()
        .zip(inst_rms.iter())
        .fold(0.0f32, |acc, (&v, &i)| acc.max(v + i));
    if peak_mix < 0.01 {
        return (None, None);
    }
    let abs_thresh = (peak_mix * 0.075).max(0.016);
    let is_active = |idx: usize| -> bool {
        let v = vocal_rms[idx];
        let i = inst_rms[idx];
        v >= abs_thresh && v >= i * 0.24
    };

    // Require 4 consecutive frames (200 ms) so isolated transient bleeds are ignored.
    const RUN: usize = 4;
    let mut first = None;
    let mut run = 0usize;
    for idx in 0..n {
        if is_active(idx) {
            run += 1;
            if run >= RUN {
                first = Some((idx + 1 - RUN) as f64 * frame_ms);
                break;
            }
        } else {
            run = 0;
        }
    }

    let mut last = None;
    run = 0;
    for idx in (0..n).rev() {
        if is_active(idx) {
            run += 1;
            if run >= RUN {
                last = Some((idx + RUN) as f64 * frame_ms);
                break;
            }
        } else {
            run = 0;
        }
    }
    (first, last)
}

enum LazyModel<T> {
    Unloaded,
    Ready(T),
    Unavailable,
}

pub struct FullAnalysisOutput {
    pub analysis: TrackAnalysis,
    pub vocals_pcm: Vec<f32>,
    pub breeze_fast_for_live: bool,
}

/// Reusable ONNX + DSP analysis suite living on `busic-automix-worker`.
pub struct AutoMixAnalyzer {
    loaders: AutoMixModelLoaders,
    beat_this: LazyModel<BeatThisModel>,
    skey: LazyModel<SKeyModel>,
    breeze: LazyModel<BreezeModel>,
    last_breeze_rtf: Option<f32>,
}

impl AutoMixAnalyzer {
    pub fn new(loaders: AutoMixModelLoaders) -> Self {
        Self {
            loaders,
            beat_this: LazyModel::Unloaded,
            skey: LazyModel::Unloaded,
            breeze: LazyModel::Unloaded,
            last_breeze_rtf: None,
        }
    }

    fn ensure_beat_this(&mut self) -> Option<&mut BeatThisModel> {
        if matches!(self.beat_this, LazyModel::Unloaded) {
            self.beat_this = match self.loaders.beat_this.as_ref().map(|f| f()) {
                Some(Ok(bytes)) => match BeatThisModel::from_bytes(&bytes) {
                    Ok(m) => {
                        log::info!("AutoMix Beat This! ONNX model loaded");
                        LazyModel::Ready(m)
                    }
                    Err(e) => {
                        log::info!("AutoMix Beat This! unavailable ({e}); using DSP fallback");
                        LazyModel::Unavailable
                    }
                },
                Some(Err(e)) => {
                    log::debug!("AutoMix Beat This! asset not loaded ({e}); using DSP fallback");
                    LazyModel::Unavailable
                }
                None => LazyModel::Unavailable,
            };
        }
        match &mut self.beat_this {
            LazyModel::Ready(m) => Some(m),
            _ => None,
        }
    }

    fn ensure_skey(&mut self) -> Option<&mut SKeyModel> {
        if matches!(self.skey, LazyModel::Unloaded) {
            self.skey = match self.loaders.skey.as_ref().map(|f| f()) {
                Some(Ok(bytes)) => match SKeyModel::from_bytes(&bytes) {
                    Ok(m) => {
                        log::info!("AutoMix S-KEY ONNX model loaded");
                        LazyModel::Ready(m)
                    }
                    Err(e) => {
                        log::info!("AutoMix S-KEY unavailable ({e}); using DSP chroma fallback");
                        LazyModel::Unavailable
                    }
                },
                Some(Err(e)) => {
                    log::debug!("AutoMix S-KEY asset not loaded ({e}); using DSP chroma fallback");
                    LazyModel::Unavailable
                }
                None => LazyModel::Unavailable,
            };
        }
        match &mut self.skey {
            LazyModel::Ready(m) => Some(m),
            _ => None,
        }
    }

    fn ensure_breeze(&mut self) -> Option<&mut BreezeModel> {
        if matches!(self.breeze, LazyModel::Unloaded) {
            self.breeze = match self.loaders.breeze.as_ref().map(|f| f()) {
                Some(Ok(bytes)) => match BreezeModel::from_bytes(&bytes) {
                    Ok(m) => {
                        log::info!("AutoMix Breeze stem analyzer loaded");
                        LazyModel::Ready(m)
                    }
                    Err(e) => {
                        log::info!("AutoMix Breeze unavailable ({e}); using 3-band EQ fallback");
                        LazyModel::Unavailable
                    }
                },
                Some(Err(e)) => {
                    log::debug!("AutoMix Breeze asset not loaded ({e})");
                    LazyModel::Unavailable
                }
                None => LazyModel::Unavailable,
            };
        }
        match &mut self.breeze {
            LazyModel::Ready(m) => Some(m),
            _ => None,
        }
    }

    /// Creates a separate `BreezeModel` instance on the background thread so the audio worker
    /// can install it for live outgoing vocal ducking without stalling playback.
    pub fn build_live_breeze_model(&self) -> Option<BreezeModel> {
        if self
            .last_breeze_rtf
            .is_some_and(|r| r >= SAFE_LIVE_BREEZE_RTF)
        {
            return None;
        }
        let bytes = self.loaders.breeze.as_ref()?().ok()?;
        BreezeModel::from_bytes(&bytes).ok()
    }

    /// Analyzes a mono 22,050 Hz window (used for the currently playing track's rolling buffer).
    /// `window_start_ms` offsets detected beat/downbeat timestamps into track-absolute time.
    pub fn analyze_mono_window(&mut self, mono_22k: &[f32], window_start_ms: f64) -> TrackAnalysis {
        let mut analysis = analyze_track_dsp(mono_22k, ANALYSIS_SAMPLE_RATE, window_start_ms);

        if let Some(bt) = self.ensure_beat_this() {
            if let Ok(pred) = bt.predict(mono_22k) {
                let beats_abs: Vec<f64> =
                    pred.beats_ms.iter().map(|&t| t + window_start_ms).collect();
                let downbeats_abs: Vec<f64> = pred
                    .downbeats_ms
                    .iter()
                    .map(|&t| t + window_start_ms)
                    .collect();
                let grid =
                    fit_beat_grid_from_times(&beats_abs, &downbeats_abs, pred.mean_peak_prob);
                analysis.bpm = grid.bpm;
                analysis.beat_period_ms = grid.beat_period_ms;
                analysis.beats_per_bar = grid.beats_per_bar;
                analysis.beats_ms = beats_abs;
                analysis.downbeats_ms = downbeats_abs;
                analysis.bpm_confidence = grid.confidence;
                analysis.backend = AnalysisBackend::OnnxBeatThis;
            }
        }

        if let Some(sk) = self.ensure_skey() {
            if let Ok(Some((key, conf))) = sk.predict(mono_22k) {
                analysis.key = Some(key);
                analysis.key_confidence = conf;
            }
        }

        analysis
    }

    /// Full analysis for an upcoming track's prefetched stereo intro (and optional vocal stem
    /// capture for glitch-free incoming vocal ducking during crossfade).
    pub fn analyze_stereo_intro(
        &mut self,
        stereo: &[f32],
        sample_rate: u32,
        capture_vocals: bool,
    ) -> FullAnalysisOutput {
        let mono_22k = stereo_to_mono_22k(stereo, sample_rate);
        let (loudness_rms, first_active_ms, _last_active_ms) =
            compute_loudness_and_active_bounds(&mono_22k, ANALYSIS_SAMPLE_RATE);

        let mut vocals_pcm = Vec::new();
        let mut breeze_inst_22k: Option<Vec<f32>> = None;
        let mut first_vocal_ms = None;
        let mut last_vocal_ms = None;
        let mut used_breeze = false;

        // Skip Breeze offline scan if a previous run showed the device is too slow (RTF > 0.75).
        let allow_breeze = self.last_breeze_rtf.is_none_or(|r| r < 0.75);
        if allow_breeze {
            if let Some(breeze) = self.ensure_breeze() {
                match scan_with_breeze(breeze, stereo, sample_rate, capture_vocals) {
                    Ok(scan) => {
                        self.last_breeze_rtf = Some(scan.rtf);
                        vocals_pcm = scan.vocals_pcm;
                        if scan.instrumental_mono_22k.len() >= MIN_SKEY_SAMPLES {
                            breeze_inst_22k = Some(scan.instrumental_mono_22k);
                        }
                        first_vocal_ms = scan.first_vocal_ms;
                        last_vocal_ms = scan.last_vocal_ms;
                        used_breeze = true;
                    }
                    Err(e) => {
                        log::debug!("Breeze intro scan skipped: {e}");
                    }
                }
            }
        }

        let mut analysis = self.analyze_mono_window(&mono_22k, 0.0);
        analysis.loudness_rms = loudness_rms;
        analysis.first_active_ms = first_active_ms;
        analysis.first_vocal_ms = first_vocal_ms;
        analysis.last_vocal_ms = last_vocal_ms;
        if used_breeze && analysis.backend == AnalysisBackend::OnnxBeatThis {
            analysis.backend = AnalysisBackend::OnnxFull;
        }

        // Re-run S-KEY on the clean instrumental stem when available (matches S-KEY's training).
        if let Some(inst) = breeze_inst_22k.as_deref() {
            if let Some(sk) = self.ensure_skey() {
                if let Ok(Some((key, conf))) = sk.predict(inst) {
                    analysis.key = Some(key);
                    analysis.key_confidence = conf;
                }
            }
        }

        let breeze_fast_for_live = used_breeze
            && self
                .last_breeze_rtf
                .is_some_and(|r| r < SAFE_LIVE_BREEZE_RTF);

        FullAnalysisOutput {
            analysis,
            vocals_pcm,
            breeze_fast_for_live,
        }
    }
}
