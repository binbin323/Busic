//! Lightweight, dependency-free analysis and transition DSP for local and streamed audio.
//! The routines operate on interleaved stereo f32 samples and are deliberately bounded so
//! analysis can run on the audio worker without allocating an unbounded amount of memory.

use std::cmp::Ordering;

const MAX_ANALYSIS_FRAMES: usize = 48_000 * 45;
const ANALYSIS_WINDOW: usize = 1024;
const ANALYSIS_HOP: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrackAnalysis {
    pub bpm: Option<f32>,
    pub beat_period_frames: Option<usize>,
    pub first_beat_frame: usize,
}

impl Default for TrackAnalysis {
    fn default() -> Self {
        Self {
            bpm: None,
            beat_period_frames: None,
            first_beat_frame: 0,
        }
    }
}

/// Estimates tempo from short-time energy onsets. It intentionally returns None for
/// speech, silence, or very short clips instead of forcing an unsafe beat alignment.
pub fn analyze_bpm(samples: &[f32], sample_rate: u32) -> TrackAnalysis {
    let frames = samples.len() / 2;
    if sample_rate == 0 || frames < ANALYSIS_WINDOW * 4 {
        return TrackAnalysis::default();
    }
    let limit = frames.min(MAX_ANALYSIS_FRAMES);
    let mut energy = Vec::with_capacity((limit - ANALYSIS_WINDOW) / ANALYSIS_HOP + 1);
    let mut pos = 0usize;
    while pos + ANALYSIS_WINDOW <= limit {
        let mut sum = 0.0f32;
        for frame in pos..pos + ANALYSIS_WINDOW {
            let i = frame * 2;
            let mono = (samples[i] + samples[i + 1]) * 0.5;
            sum += mono * mono;
        }
        energy.push((sum / ANALYSIS_WINDOW as f32).sqrt());
        pos += ANALYSIS_HOP;
    }
    if energy.len() < 8 {
        return TrackAnalysis::default();
    }

    let mut sorted = energy.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
    let baseline = sorted[sorted.len() / 2].max(1.0e-6);
    let threshold = baseline * 1.35;
    let mut onsets = Vec::new();
    for i in 1..energy.len() - 1 {
        let rise = energy[i] - energy[i - 1];
        if rise > 0.0 && energy[i] >= threshold && energy[i] >= energy[i + 1] {
            if onsets.last().is_none_or(|last| i - *last >= 2) {
                onsets.push(i);
            }
        }
    }
    if onsets.len() < 4 {
        return TrackAnalysis::default();
    }

    let mut intervals: Vec<usize> = onsets
        .windows(2)
        .map(|pair| pair[1] - pair[0])
        .filter(|&v| v > 0)
        .collect();
    if intervals.is_empty() {
        return TrackAnalysis::default();
    }
    intervals.sort_unstable();
    let interval = intervals[intervals.len() / 2];
    let seconds = interval as f32 * ANALYSIS_HOP as f32 / sample_rate as f32;
    if seconds <= 0.0 {
        return TrackAnalysis::default();
    }
    let mut bpm = 60.0 / seconds;
    while bpm < 80.0 {
        bpm *= 2.0;
    }
    while bpm > 180.0 {
        bpm *= 0.5;
    }
    if !(60.0..=200.0).contains(&bpm) {
        return TrackAnalysis::default();
    }
    let period = (sample_rate as f32 * 60.0 / bpm).round().max(1.0) as usize;
    TrackAnalysis {
        bpm: Some(bpm),
        beat_period_frames: Some(period),
        first_beat_frame: onsets[0] * ANALYSIS_HOP,
    }
}

/// Returns the first beat at or after `frame`, using the detected beat grid.
pub fn next_beat_frame(frame: usize, analysis: TrackAnalysis) -> usize {
    let Some(period) = analysis.beat_period_frames else {
        return frame;
    };
    if frame <= analysis.first_beat_frame {
        return analysis.first_beat_frame;
    }
    let delta = frame - analysis.first_beat_frame;
    analysis.first_beat_frame + ((delta + period - 1) / period) * period
}

/// Offline overlap-add time stretching. `tempo_ratio > 1` makes the material faster
/// while keeping the analysis/synthesis window at the same nominal pitch region.
pub fn time_stretch_stereo(input: &[f32], tempo_ratio: f32) -> Vec<f32> {
    let ratio = tempo_ratio.clamp(0.94, 1.06);
    let frames = input.len() / 2;
    if frames < 2 || (ratio - 1.0).abs() < 0.001 {
        return input.to_vec();
    }
    let window = 1024usize.min(frames.next_power_of_two()).max(64);
    let overlap = window / 2;
    let analysis_hop = overlap;
    let synthesis_hop = ((analysis_hop as f32 / ratio).round() as usize).max(1);
    let estimate = ((frames as f32 / ratio) as usize + window).max(window);
    let mut out = vec![0.0f32; estimate * 2];
    let mut weights = vec![0.0f32; estimate];
    let mut in_pos = 0usize;
    let mut out_pos = 0usize;
    while in_pos + window <= frames && out_pos + window <= estimate {
        for n in 0..window {
            let phase = std::f32::consts::PI * n as f32 / (window - 1) as f32;
            let w = 0.5 - 0.5 * phase.cos();
            let src = (in_pos + n) * 2;
            let dst = (out_pos + n) * 2;
            out[dst] += input[src] * w;
            out[dst + 1] += input[src + 1] * w;
            weights[out_pos + n] += w;
        }
        in_pos += analysis_hop;
        out_pos += synthesis_hop;
    }
    for frame in 0..estimate {
        let w = weights[frame];
        if w > 1.0e-6 {
            out[frame * 2] /= w;
            out[frame * 2 + 1] /= w;
        }
    }
    let output_frames = ((frames as f32 / ratio).round() as usize).min(estimate);
    out.truncate(output_frames * 2);
    out
}

/// A continuous streaming WSOLA-style stretcher.
///
/// Unlike the old packet-local OLA helper, this object keeps its analysis and
/// synthesis phase across decoder packets. Its overlap-add tail is retained
/// until all future grains that can touch it have been rendered, which avoids
/// packet-boundary clicks and zipper noise.
pub struct StreamingWsola {
    sample_rate: u32,
    ratio: f32,
    window: usize,
    overlap: usize,
    analysis_hop: usize,
    synthesis_hop: usize,
    input: Vec<f32>,
    input_pos: usize,
    output_accum: Vec<f32>,
    output_weight: Vec<f32>,
    output_cursor: usize,
    emitted_frames: usize,
    ready: Vec<f32>,
    ready_offset: usize,
    previous_input_start: Option<usize>,
}

impl StreamingWsola {
    pub fn new(sample_rate: u32) -> Self {
        let window = 1024usize;
        let overlap = window / 2;
        Self {
            sample_rate: sample_rate.max(1),
            ratio: 1.0,
            window,
            overlap,
            analysis_hop: overlap,
            synthesis_hop: overlap,
            input: Vec::new(),
            input_pos: 0,
            output_accum: Vec::new(),
            output_weight: Vec::new(),
            output_cursor: 0,
            emitted_frames: 0,
            ready: Vec::new(),
            ready_offset: 0,
            previous_input_start: None,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new(self.sample_rate);
    }

    pub fn set_ratio(&mut self, ratio: f32) {
        let next = ratio.clamp(0.94, 1.06);
        self.ratio = next;
        self.synthesis_hop = ((self.analysis_hop as f32 / next).round() as usize).max(1);
    }

    pub fn available_frames(&self) -> usize {
        self.ready.len().saturating_sub(self.ready_offset) / 2
    }

    pub fn push_stereo(&mut self, samples: &[f32]) {
        self.input.extend_from_slice(samples);
        self.render_available();
    }

    pub fn pull_stereo(&mut self, frames: usize, out: &mut Vec<f32>) -> usize {
        let available = self.available_frames();
        let take = frames.min(available);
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
        while self.input.len() / 2 >= self.input_pos + self.window {
            let start = self.choose_analysis_start();
            let out_start = self.output_cursor;
            let required = (out_start + self.window) * 2;
            if self.output_accum.len() < required {
                self.output_accum.resize(required, 0.0);
                self.output_weight.resize(out_start + self.window, 0.0);
            }
            for n in 0..self.window {
                let phase = std::f32::consts::PI * n as f32 / (self.window - 1) as f32;
                let weight = 0.5 - 0.5 * phase.cos();
                let src = (start + n) * 2;
                let dst = (out_start + n) * 2;
                self.output_accum[dst] += self.input[src] * weight;
                self.output_accum[dst + 1] += self.input[src + 1] * weight;
                self.output_weight[out_start + n] += weight;
            }
            self.previous_input_start = Some(start);
            self.input_pos = start + self.analysis_hop;
            self.output_cursor += self.synthesis_hop;
            self.emit_safe_output(self.output_cursor);
        }
    }

    fn choose_analysis_start(&self) -> usize {
        let expected = self.input_pos;
        let Some(previous) = self.previous_input_start else {
            return expected;
        };
        let search = (self.overlap / 4).min(192);
        let min_start = expected.saturating_sub(search);
        let max_start = (expected + search).min(
            (self.input.len() / 2).saturating_sub(self.window),
        );
        let previous_tail = previous + self.analysis_hop;
        let mut best = expected;
        let mut best_score = f32::NEG_INFINITY;
        for candidate in min_start..=max_start {
            let mut dot = 0.0f32;
            let mut energy_a = 1.0e-9f32;
            let mut energy_b = 1.0e-9f32;
            for n in 0..self.overlap {
                let a = (previous_tail + n).min(self.input.len() / 2 - 1) * 2;
                let b = (candidate + n).min(self.input.len() / 2 - 1) * 2;
                let pa = (self.input[a] + self.input[a + 1]) * 0.5;
                let pb = (self.input[b] + self.input[b + 1]) * 0.5;
                dot += pa * pb;
                energy_a += pa * pa;
                energy_b += pb * pb;
            }
            let score = dot / (energy_a * energy_b).sqrt();
            if score > best_score {
                best_score = score;
                best = candidate;
            }
        }
        best
    }

    fn emit_safe_output(&mut self, safe_until: usize) {
        let end = safe_until.min(self.output_accum.len() / 2);
        while self.emitted_frames < end {
            let i = self.emitted_frames * 2;
            let weight = self.output_weight[self.emitted_frames].max(1.0e-6);
            self.ready.push(self.output_accum[i] / weight);
            self.ready.push(self.output_accum[i + 1] / weight);
            self.emitted_frames += 1;
        }
        if self.emitted_frames >= self.window * 4 {
            let drop_frames = self.emitted_frames - self.window * 2;
            self.output_accum.drain(..drop_frames * 2);
            self.output_weight.drain(..drop_frames);
            self.emitted_frames -= drop_frames;
            self.output_cursor = self.output_cursor.saturating_sub(drop_frames);
        }
    }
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
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beat_grid_is_monotonic() {
        let analysis = TrackAnalysis {
            bpm: Some(120.0),
            beat_period_frames: Some(24_000),
            first_beat_frame: 100,
        };
        assert_eq!(next_beat_frame(100, analysis), 100);
        assert_eq!(next_beat_frame(24_100, analysis), 24_100);
        assert!(next_beat_frame(24_101, analysis) > 24_101);
    }

    #[test]
    fn stretch_changes_duration_without_empty_output() {
        let input: Vec<f32> = (0..20_000)
            .map(|i| (i as f32 * 0.01).sin())
            .flat_map(|v| [v, v])
            .collect();
        let output = time_stretch_stereo(&input, 1.05);
        assert!(!output.is_empty());
        assert!(output.len() < input.len());
    }

    #[test]
    fn streaming_wsola_preserves_continuity_across_small_packets() {
        let input: Vec<f32> = (0..48_000 * 2)
            .map(|i| (i as f32 * 0.013).sin())
            .flat_map(|v| [v, v])
            .collect();
        let mut stretcher = StreamingWsola::new(48_000);
        stretcher.set_ratio(1.04);
        let mut output = Vec::new();
        for chunk in input.chunks(320 * 2) {
            stretcher.push_stereo(chunk);
            stretcher.pull_stereo(320, &mut output);
        }
        while stretcher.available_frames() > 0 {
            stretcher.pull_stereo(1024, &mut output);
        }
        assert!(output.len() > 20_000);
        assert!(output.iter().all(|sample| sample.is_finite()));
    }

    #[test]
    fn equal_power_mix_has_both_endpoints() {
        let current = vec![1.0; 20];
        let next = vec![0.5; 20];
        let out = mix_equal_power(&current, &next, 0, 10);
        assert!(out[0] > 0.9);
        assert!(out[18] > 0.4);
    }
}
