pub mod model;
pub mod resampler;
pub mod stft;

use std::sync::{Arc, OnceLock, RwLock};

use busic_core::model::{StemEngineStatus, StemSeparationConfig};

use self::model::BreezeModel;
use self::resampler::{BreezeStemStream, PcmBlock};
use self::stft::BreezeStft;

pub type ModelBytesLoader = Arc<dyn Fn() -> Result<Vec<u8>, String> + Send + Sync>;

/// Process-wide live controller bridging the UI stem mixer and the real-time audio processor.
pub struct LiveStemController {
    config: RwLock<StemSeparationConfig>,
    status: RwLock<StemEngineStatus>,
}

static GLOBAL_STEM_CONTROLLER: OnceLock<LiveStemController> = OnceLock::new();

impl LiveStemController {
    pub fn global() -> &'static Self {
        GLOBAL_STEM_CONTROLLER.get_or_init(|| Self {
            config: RwLock::new(StemSeparationConfig::default()),
            status: RwLock::new(StemEngineStatus::Idle),
        })
    }

    pub fn desired_config(&self) -> StemSeparationConfig {
        self.config.read().map(|c| *c).unwrap_or_default()
    }

    pub fn update_config(&self, config: StemSeparationConfig) {
        if let Ok(mut guard) = self.config.write() {
            *guard = config;
        }
    }

    pub fn status(&self) -> StemEngineStatus {
        self.status
            .read()
            .map(|s| *s)
            .unwrap_or(StemEngineStatus::Idle)
    }

    pub fn publish_status(&self, status: StemEngineStatus) {
        if let Ok(mut guard) = self.status.write() {
            *guard = status;
        }
    }
}

/// Separates decoded stereo f32 audio in playback order while preserving input sample rate and frame count.
pub struct BreezeStemProcessor {
    model_loader: Option<ModelBytesLoader>,
    sample_rate: usize,
    supported: bool,
    model: Option<BreezeModel>,
    stream: Option<BreezeStemStream>,
    failed: bool,
    fade_step: f32,
    vocal_gain: f32,
    accompaniment_gain: f32,
    /// Optional AutoMix gain override `(vocal, accompaniment)` used only while the user's
    /// manual `LiveStemController` separation is disabled, so UI status badges stay untouched.
    automix_override: Option<(f32, f32)>,
}

impl BreezeStemProcessor {
    pub fn new(model_loader: Option<ModelBytesLoader>) -> Self {
        Self {
            model_loader,
            sample_rate: 44_100,
            supported: true,
            model: None,
            stream: None,
            failed: false,
            fade_step: 1.0 / (44_100.0 * 0.020),
            vocal_gain: 1.0,
            accompaniment_gain: 1.0,
            automix_override: None,
        }
    }

    pub fn has_model(&self) -> bool {
        self.model.is_some()
    }

    /// Installs a `BreezeModel` created on a background thread so real-time transitions can
    /// activate vocal ducking without blocking the audio worker to compile the ONNX graph.
    pub fn install_preloaded_model(&mut self, model: BreezeModel) {
        if self.model.is_none() {
            self.model = Some(model);
            self.failed = false;
        }
    }

    pub fn set_automix_override(&mut self, gains: Option<(f32, f32)>) {
        self.automix_override = gains.map(|(v, a)| (v.clamp(0.0, 1.5), a.clamp(0.0, 1.5)));
    }

    pub fn configure(&mut self, sample_rate: u32) {
        self.clear_stream();
        self.sample_rate = sample_rate as usize;
        self.supported = (8_000..=384_000).contains(&sample_rate);
        self.fade_step = 1.0 / (sample_rate as f32 * 0.020).max(1.0);
        LiveStemController::global().publish_status(if self.supported {
            StemEngineStatus::Idle
        } else {
            StemEngineStatus::Unsupported
        });
    }

    pub fn flush(&mut self) {
        self.clear_stream();
        LiveStemController::global().publish_status(if self.supported {
            StemEngineStatus::Idle
        } else {
            StemEngineStatus::Unsupported
        });
    }

    pub fn reset(&mut self) {
        self.clear_stream();
        self.model = None;
        LiveStemController::global().publish_status(StemEngineStatus::Idle);
    }

    /// Processes interleaved stereo f32 samples and appends output stereo f32 samples into `out`.
    pub fn process_stereo(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if input.is_empty() {
            return;
        }
        if !self.supported {
            LiveStemController::global().publish_status(StemEngineStatus::Unsupported);
            out.extend_from_slice(input);
            return;
        }

        let mut offset_frames = 0usize;
        let total_frames = input.len() / 2;

        while offset_frames < total_frames {
            let user_config = LiveStemController::global().desired_config();
            let config = effective_stem_config(user_config, self.automix_override);
            if !config.enabled {
                self.failed = false;
            }

            if self.stream.is_none()
                && config.enabled
                && !self.failed
                && ((config.vocal_gain - 1.0).abs() > 1e-4
                    || (config.accompaniment_gain - 1.0).abs() > 1e-4)
            {
                if user_config.enabled {
                    LiveStemController::global().publish_status(StemEngineStatus::Buffering);
                }
                match self.ensure_model_and_stream() {
                    Ok(()) => {}
                    Err(err) => {
                        self.fail_breeze(&err, user_config.enabled);
                    }
                }
            }

            if self.stream.is_none() {
                if !self.failed || !user_config.enabled {
                    LiveStemController::global().publish_status(StemEngineStatus::Idle);
                }
                out.extend_from_slice(&input[offset_frames * 2..]);
                return;
            }

            if !config.enabled
                && (self.vocal_gain - 1.0).abs() < 1e-6
                && (self.accompaniment_gain - 1.0).abs() < 1e-6
            {
                if let Some(active) = self.stream.take() {
                    LiveStemController::global().publish_status(StemEngineStatus::Idle);
                    if active.buffered_frames() > 0 {
                        write_pending_dry(out, &active);
                    }
                }
                out.extend_from_slice(&input[offset_frames * 2..]);
                return;
            }

            // Copy up to the remaining capacity of the current block.
            let (copied, block_full) = {
                let active = self.stream.as_mut().unwrap();
                let blk = active.input_mut();
                let need = blk.frames.saturating_sub(blk.written);
                let avail = total_frames - offset_frames;
                let count = need.min(avail);
                let dst_start = blk.written * 2;
                let src_start = offset_frames * 2;
                blk.samples[dst_start..dst_start + count * 2]
                    .copy_from_slice(&input[src_start..src_start + count * 2]);
                blk.written += count;
                (count, blk.written >= blk.frames)
            };
            offset_frames += copied;

            if !block_full {
                continue;
            }

            let finish_res = {
                let active = self.stream.as_mut().unwrap();
                let model = self.model.as_mut().unwrap();
                active.finish_block(model)
            };

            match finish_res {
                Ok(Some(ready_slot)) => {
                    let (rate, ready_frames) = {
                        let active = self.stream.as_ref().unwrap();
                        (active.sample_rate(), active.block(ready_slot).written)
                    };
                    if let Some(active) = self.stream.take() {
                        let ready_blk = active.block(ready_slot);
                        if ready_frames > 0 {
                            self.write_mix(out, ready_blk, &active.vocals, rate, config);
                        }
                        self.stream = Some(active);
                    }
                    LiveStemController::global().publish_status(if user_config.enabled {
                        StemEngineStatus::Active
                    } else {
                        StemEngineStatus::Idle
                    });
                }
                Ok(None) => {}
                Err(err) => {
                    let active = self.stream.take();
                    self.fail_breeze(&err, user_config.enabled);
                    if let Some(active) = active {
                        write_pending_dry(out, &active);
                    }
                }
            }
        }
    }

    /// Drains any buffered frames at end-of-stream so playback frame count matches input exactly.
    pub fn drain(&mut self, out: &mut Vec<f32>) {
        let Some(mut active) = self.stream.take() else {
            return;
        };
        let user_config = LiveStemController::global().desired_config();
        let config = effective_stem_config(user_config, self.automix_override);
        let rate = active.sample_rate();
        while active.buffered_frames() > 0 {
            let Some(model) = self.model.as_mut() else {
                write_pending_dry(out, &active);
                break;
            };
            match active.finish_block(model) {
                Ok(Some(ready_slot)) => {
                    let ready_blk = active.block(ready_slot);
                    self.write_mix(out, ready_blk, &active.vocals, rate, config);
                }
                Ok(None) => {}
                Err(err) => {
                    self.fail_breeze(&err, user_config.enabled);
                    write_pending_dry(out, &active);
                    break;
                }
            }
        }
        if !self.failed || !user_config.enabled {
            LiveStemController::global().publish_status(if user_config.enabled {
                StemEngineStatus::Active
            } else {
                StemEngineStatus::Idle
            });
        }
    }

    fn ensure_model_and_stream(&mut self) -> Result<(), String> {
        if self.model.is_none() {
            let loader = self
                .model_loader
                .as_ref()
                .ok_or_else(|| "Breeze model loader unavailable".to_string())?;
            let bytes = loader()?;
            self.model = Some(BreezeModel::from_bytes(&bytes)?);
        }
        let model = self.model.as_mut().unwrap();
        self.stream = Some(BreezeStemStream::new(self.sample_rate, model));
        Ok(())
    }

    fn write_mix(
        &mut self,
        out: &mut Vec<f32>,
        block: &PcmBlock,
        vocals: &[f32],
        rate: usize,
        config: StemSeparationConfig,
    ) {
        let target_vocal = if config.enabled {
            config.vocal_gain
        } else {
            1.0
        };
        let target_acc = if config.enabled {
            config.accompaniment_gain
        } else {
            1.0
        };
        let mut position = block.phase as i64;
        let rate_i64 = rate as i64;
        out.reserve(block.written * 2);

        for frame in 0..block.written {
            self.vocal_gain +=
                (target_vocal - self.vocal_gain).clamp(-self.fade_step, self.fade_step);
            self.accompaniment_gain +=
                (target_acc - self.accompaniment_gain).clamp(-self.fade_step, self.fade_step);
            let vocal_weight = self.vocal_gain - self.accompaniment_gain;
            let vocal_index = ((position / rate_i64) as usize) * 2;
            let fraction = (position % rate_i64) as f32 / rate as f32;
            let vocal_left = interpolate(vocals, vocal_index, fraction);
            let vocal_right = interpolate(vocals, vocal_index + 1, fraction);
            let dry_left = block.samples[frame * 2] * self.accompaniment_gain;
            let dry_right = block.samples[frame * 2 + 1] * self.accompaniment_gain;
            let out_l = sanitize(dry_left + vocal_left * vocal_weight);
            let out_r = sanitize(dry_right + vocal_right * vocal_weight);
            out.push(out_l);
            out.push(out_r);
            position += BreezeStft::SAMPLE_RATE as i64;
        }
    }

    fn clear_stream(&mut self) {
        self.stream = None;
        self.failed = false;
        self.vocal_gain = 1.0;
        self.accompaniment_gain = 1.0;
        self.automix_override = None;
    }

    fn fail_breeze(&mut self, err: &str, report_to_ui: bool) {
        log::warn!("Breeze processing failed; falling back to original mix: {err}");
        self.clear_stream();
        self.failed = true;
        self.model = None;
        LiveStemController::global().publish_status(if report_to_ui {
            StemEngineStatus::Failed
        } else {
            StemEngineStatus::Idle
        });
    }
}

#[inline]
fn effective_stem_config(
    user: StemSeparationConfig,
    automix_override: Option<(f32, f32)>,
) -> StemSeparationConfig {
    if user.enabled {
        user
    } else if let Some((vocal_gain, accompaniment_gain)) = automix_override {
        StemSeparationConfig {
            enabled: true,
            vocal_gain,
            accompaniment_gain,
        }
    } else {
        user
    }
}

#[inline]
fn interpolate(samples: &[f32], index: usize, fraction: f32) -> f32 {
    samples[index] + (samples[index + 2] - samples[index]) * fraction
}

#[inline]
fn sanitize(sample: f32) -> f32 {
    if sample.is_finite() {
        sample.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

fn write_pending_dry(out: &mut Vec<f32>, active: &BreezeStemStream) {
    for index in 0..active.buffered_blocks() {
        let blk = active.pending_block(index);
        for frame in 0..blk.written {
            out.push(sanitize(blk.samples[frame * 2]));
            out.push(sanitize(blk.samples[frame * 2 + 1]));
        }
    }
}

pub fn pcm16_to_float_sample(sample: i16) -> f32 {
    sample as f32 / 32768.0
}

pub fn float_sample_to_pcm16(sample: f32) -> i16 {
    (sample.clamp(-1.0, 1.0) * 32768.0)
        .round()
        .min(32767.0)
        .max(-32768.0) as i16
}

#[cfg(test)]
mod tests {
    use super::*;
    use busic_core::model::StemPreset;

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
    fn pcm16_float_conversions_clamp_and_round_trip_accurately() {
        assert!((pcm16_to_float_sample(0) - 0.0).abs() < 1e-4);
        assert!((pcm16_to_float_sample(i16::MIN) - (-1.0)).abs() < 1e-4);
        assert_eq!(float_sample_to_pcm16(1.5), i16::MAX);
        assert_eq!(float_sample_to_pcm16(-1.5), i16::MIN);
        for value in i16::MIN..=i16::MAX {
            assert_eq!(value, float_sample_to_pcm16(pcm16_to_float_sample(value)));
        }
        let mid = float_sample_to_pcm16(0.5);
        assert!((pcm16_to_float_sample(mid) - 0.5).abs() < 0.001);
    }
}
