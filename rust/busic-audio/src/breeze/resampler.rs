use std::f64::consts::PI;

use super::model::BreezeModel;
use super::stft::BreezeStft;

pub struct PcmBlock {
    pub samples: Vec<f32>,
    /// Distance from the exact model block boundary to the first native sample, in SAMPLE_RATE units.
    pub phase: i32,
    pub frames: usize,
    pub written: usize,
}

impl PcmBlock {
    pub fn new(capacity: usize) -> Self {
        Self {
            samples: vec![0.0; capacity * BreezeStft::CHANNELS],
            phase: 0,
            frames: 0,
            written: 0,
        }
    }
}

pub struct BreezeStemStream {
    sample_rate: usize,
    stft: BreezeStft,
    block_numerator: usize,
    // Keep the two pending blocks and the input block. Rotate into a spare slot so the caller can mix the output.
    blocks: [PcmBlock; 4],
    resampler: Option<BreezeInputResampler>,
    analysis_block: Vec<f32>,
    lookahead: Vec<f32>,
    pub vocals: Vec<f32>,
    input_slot: usize,
    complete_blocks: usize,
}

impl BreezeStemStream {
    pub fn new(sample_rate: usize, model: &mut BreezeModel) -> Self {
        let block_numerator = BreezeStft::BLOCK_FRAMES * sample_rate;
        let capacity = (block_numerator + BreezeStft::SAMPLE_RATE - 1) / BreezeStft::SAMPLE_RATE;
        let resampler = if sample_rate == BreezeStft::SAMPLE_RATE {
            None
        } else {
            Some(BreezeInputResampler::new(sample_rate))
        };
        let mut stream = Self {
            sample_rate,
            stft: BreezeStft::new(),
            block_numerator,
            blocks: [
                PcmBlock::new(capacity),
                PcmBlock::new(capacity),
                PcmBlock::new(capacity),
                PcmBlock::new(capacity),
            ],
            resampler,
            analysis_block: vec![0.0; BreezeStft::BLOCK_FRAMES * BreezeStft::CHANNELS],
            lookahead: vec![0.0; BreezeStft::HOP_SIZE * BreezeStft::CHANNELS],
            vocals: vec![0.0; (BreezeStft::BLOCK_FRAMES + 1) * BreezeStft::CHANNELS],
            input_slot: 0,
            complete_blocks: 0,
        };
        model.reset();
        stream.prepare_input(0);
        stream
    }

    #[inline]
    fn slot_back(&self, offset: usize) -> usize {
        (self.input_slot + self.blocks.len() - offset) % self.blocks.len()
    }

    pub fn input_mut(&mut self) -> &mut PcmBlock {
        let idx = self.input_slot;
        &mut self.blocks[idx]
    }

    pub fn input(&self) -> &PcmBlock {
        &self.blocks[self.input_slot]
    }

    pub fn buffered_frames(&self) -> usize {
        (0..=self.complete_blocks)
            .map(|offset| self.blocks[self.slot_back(offset)].written)
            .sum()
    }

    pub fn buffered_blocks(&self) -> usize {
        self.complete_blocks + 1
    }

    pub fn pending_block(&self, index: usize) -> &PcmBlock {
        let offset = self.complete_blocks - index;
        &self.blocks[self.slot_back(offset)]
    }

    /// Finalize the current block and return the slot index of the oldest block once its vocal overlap is complete.
    pub fn finish_block(&mut self, model: &mut BreezeModel) -> Result<Option<usize>, String> {
        let cur_idx = self.input_slot;
        let current_written = self.blocks[cur_idx].written;
        let current_frames = self.blocks[cur_idx].frames;
        if current_written < current_frames {
            self.blocks[cur_idx].samples
                [current_written * BreezeStft::CHANNELS..current_frames * BreezeStft::CHANNELS]
                .fill(0.0);
        }

        let prev_idx = if self.complete_blocks >= 1 {
            Some(self.slot_back(1))
        } else {
            None
        };
        let oldest_idx = if self.complete_blocks >= 2 {
            Some(self.slot_back(2))
        } else {
            None
        };

        if let Some(p_idx) = prev_idx {
            if let Some(resampler) = &self.resampler {
                let oldest_ref = oldest_idx.map(|i| &self.blocks[i]);
                resampler.convert(
                    &self.blocks[p_idx],
                    oldest_ref,
                    Some(&self.blocks[cur_idx]),
                    &mut self.analysis_block,
                );
                resampler.convert(
                    &self.blocks[cur_idx],
                    Some(&self.blocks[p_idx]),
                    None,
                    &mut self.lookahead,
                );
            } else {
                let a_len = self.analysis_block.len();
                self.analysis_block
                    .copy_from_slice(&self.blocks[p_idx].samples[..a_len]);
                let la_len = self.lookahead.len();
                self.lookahead
                    .copy_from_slice(&self.blocks[cur_idx].samples[..la_len]);
            }
            self.stft
                .analyze(&self.analysis_block, &self.lookahead, &mut model.spectrum);
            model.run()?;
            let synthesized = self
                .stft
                .synthesize_vocals(&model.stems, &mut self.vocals)?;
            if synthesized != oldest_idx.is_some() {
                return Err("Breeze STFT priming mismatch".to_string());
            }
        }

        let current_phase = self.blocks[cur_idx].phase;
        let next_phase = current_phase + (current_frames * BreezeStft::SAMPLE_RATE) as i32
            - self.block_numerator as i32;
        self.input_slot = (self.input_slot + 1) % self.blocks.len();
        self.complete_blocks = (self.complete_blocks + 1).min(2);
        self.prepare_input(next_phase);
        Ok(oldest_idx)
    }

    pub fn block(&self, slot: usize) -> &PcmBlock {
        &self.blocks[slot]
    }

    fn prepare_input(&mut self, phase: i32) {
        let block_num = self.block_numerator as i32;
        let sr = BreezeStft::SAMPLE_RATE as i32;
        let frames = ((block_num - phase + sr - 1) / sr).max(1) as usize;
        let idx = self.input_slot;
        self.blocks[idx].phase = phase;
        self.blocks[idx].frames = frames;
        self.blocks[idx].written = 0;
    }

    pub fn sample_rate(&self) -> usize {
        self.sample_rate
    }
}

/// Band-limited input resampling with phase carried across blocks, including Hi-Res sources.
struct BreezeInputResampler {
    sample_rate: i32,
    coefficients: Vec<[f32; Self::TAPS]>,
}

impl BreezeInputResampler {
    const TAPS: usize = 32;
    const FIRST_TAP: i32 = (Self::TAPS / 2 - 1) as i32;
    const PHASES: usize = 256;

    fn new(sample_rate: usize) -> Self {
        let cutoff = (1.0_f64).min(BreezeStft::SAMPLE_RATE as f64 / sample_rate as f64) * 0.95;
        let mut coefficients = Vec::with_capacity(Self::PHASES);
        for phase in 0..Self::PHASES {
            let fraction = phase as f64 / Self::PHASES as f64;
            let mut weights = [0.0f32; Self::TAPS];
            let mut sum = 0.0f32;
            for (tap, w) in weights.iter_mut().enumerate() {
                let offset = tap as f64 - Self::FIRST_TAP as f64 - fraction;
                let angle = PI * offset;
                let sinc = if angle == 0.0 {
                    cutoff
                } else {
                    (angle * cutoff).sin() / angle
                };
                let window = 0.5 + 0.5 * (angle / (Self::TAPS as f64 / 2.0)).cos();
                *w = (sinc * window) as f32;
                sum += *w;
            }
            for w in &mut weights {
                *w /= sum;
            }
            coefficients.push(weights);
        }
        Self {
            sample_rate: sample_rate as i32,
            coefficients,
        }
    }

    fn convert(
        &self,
        block: &PcmBlock,
        before: Option<&PcmBlock>,
        after: Option<&PcmBlock>,
        output: &mut [f32],
    ) {
        let sr = BreezeStft::SAMPLE_RATE as i32;
        let mut position = -block.phase;
        let mut i = 0;
        while i < output.len() {
            let center = position.div_euclid(sr);
            let phase = position - center * sr;
            let phase_idx =
                ((phase as usize) * Self::PHASES / BreezeStft::SAMPLE_RATE).min(Self::PHASES - 1);
            let weights = &self.coefficients[phase_idx];
            let mut left = 0.0f32;
            let mut right = 0.0f32;
            for (tap, &weight) in weights.iter().enumerate() {
                let frame = center - Self::FIRST_TAP + tap as i32;
                let (source, index) = if frame < 0 {
                    let Some(b) = before else { continue };
                    let idx = b.frames as i32 + frame;
                    if idx < 0 || idx as usize >= b.frames {
                        continue;
                    }
                    (b, idx as usize)
                } else if frame >= block.frames as i32 {
                    let Some(a) = after else { continue };
                    let idx = frame - block.frames as i32;
                    if idx < 0 || idx as usize >= a.frames {
                        continue;
                    }
                    (a, idx as usize)
                } else {
                    (block, frame as usize)
                };
                left += source.samples[index * BreezeStft::CHANNELS] * weight;
                right += source.samples[index * BreezeStft::CHANNELS + 1] * weight;
            }
            output[i] = left;
            output[i + 1] = right;
            position += self.sample_rate;
            i += BreezeStft::CHANNELS;
        }
    }
}
