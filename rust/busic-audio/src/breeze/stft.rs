use std::f64::consts::PI;
use std::sync::OnceLock;

/// Periodic Hann analysis and weighted overlap-add for Breeze's planar complex tensors.
pub struct BreezeStft {
    real: Vec<f32>,
    imaginary: Vec<f32>,
    history: Vec<f32>,
    overlap: [Vec<f32>; Self::CHANNELS],
    weights: Vec<f32>,
    primed: bool,
}

struct StftTables {
    bit_reverse: Vec<usize>,
    window: Vec<f32>,
    cosine: Vec<f32>,
    forward_sine: Vec<f32>,
    inverse_sine: Vec<f32>,
}

static TABLES: OnceLock<StftTables> = OnceLock::new();

fn tables() -> &'static StftTables {
    TABLES.get_or_init(|| {
        let fft_size = BreezeStft::FFT_SIZE;
        let bins = BreezeStft::BINS;
        let bit_reverse: Vec<usize> = (0..fft_size)
            .map(|i| ((i as u32).reverse_bits() >> 21) as usize)
            .collect();
        let window: Vec<f32> = (0..fft_size)
            .map(|i| (0.5 - 0.5 * (2.0 * PI * i as f64 / fft_size as f64).cos()) as f32)
            .collect();
        let cosine: Vec<f32> = (0..bins)
            .map(|i| (2.0 * PI * i as f64 / fft_size as f64).cos() as f32)
            .collect();
        let forward_sine: Vec<f32> = (0..bins)
            .map(|i| (-2.0 * PI * i as f64 / fft_size as f64).sin() as f32)
            .collect();
        let inverse_sine: Vec<f32> = forward_sine.iter().map(|&v| -v).collect();
        StftTables {
            bit_reverse,
            window,
            cosine,
            forward_sine,
            inverse_sine,
        }
    })
}

impl BreezeStft {
    pub const SAMPLE_RATE: usize = 44_100;
    pub const CHANNELS: usize = 2;
    pub const HOP_SIZE: usize = 512;
    pub const BLOCK_FRAMES: usize = 4096;
    pub const HOPS_PER_BLOCK: usize = Self::BLOCK_FRAMES / Self::HOP_SIZE;
    pub const FFT_SIZE: usize = 2048;
    pub const CENTER: usize = Self::FFT_SIZE / 2;
    pub const BINS: usize = Self::FFT_SIZE / 2;

    pub fn new() -> Self {
        let overlap_len = Self::BLOCK_FRAMES * 2 + Self::FFT_SIZE;
        Self {
            real: vec![0.0; Self::FFT_SIZE],
            imaginary: vec![0.0; Self::FFT_SIZE],
            history: vec![0.0; Self::CENTER * Self::CHANNELS],
            overlap: [vec![0.0; overlap_len], vec![0.0; overlap_len]],
            weights: vec![0.0; overlap_len],
            primed: false,
        }
    }

    pub fn analyze(&mut self, audio: &[f32], lookahead: &[f32], spectrum: &mut [f32]) {
        let tbl = tables();
        let history_len = self.history.len();
        let audio_len = audio.len();

        for hop in 0..Self::HOPS_PER_BLOCK {
            let start = (hop * Self::HOP_SIZE) as isize - Self::CENTER as isize;
            for channel in 0..Self::CHANNELS {
                for i in 0..Self::FFT_SIZE {
                    let frame = start + i as isize;
                    let index = frame * Self::CHANNELS as isize + channel as isize;
                    let sample = if frame < 0 {
                        self.history[(index + history_len as isize) as usize]
                    } else if frame >= Self::BLOCK_FRAMES as isize {
                        lookahead[(index - audio_len as isize) as usize]
                    } else {
                        audio[index as usize]
                    };
                    self.real[i] = sample * tbl.window[i];
                }
                self.imaginary.fill(0.0);
                self.fft(false);
                let base = (hop * 4 + channel * 2) * Self::BINS;
                spectrum[base..base + Self::BINS].copy_from_slice(&self.real[..Self::BINS]);
                spectrum[base + Self::BINS..base + Self::BINS * 2]
                    .copy_from_slice(&self.imaginary[..Self::BINS]);
            }
        }
        let hist_start = audio.len() - history_len;
        self.history.copy_from_slice(&audio[hist_start..]);
    }

    pub fn synthesize_vocals(&mut self, stems: &[f32], vocals: &mut [f32]) -> Result<bool, String> {
        let tbl = tables();
        let offset = if self.primed { Self::BLOCK_FRAMES } else { 0 };

        for hop in 0..Self::HOPS_PER_BLOCK {
            let start = offset + hop * Self::HOP_SIZE;
            for i in 0..Self::FFT_SIZE {
                self.weights[start + i] += tbl.window[i] * tbl.window[i];
            }

            // Each hop emits four stems in [L real, L imag, R real, R imag] planes.
            // The first stem is vocals. Its aligned residual in the input is the accompaniment.
            for channel in 0..Self::CHANNELS {
                let base = (hop * 16 + channel * 2) * Self::BINS;
                self.real[..Self::BINS].copy_from_slice(&stems[base..base + Self::BINS]);
                self.imaginary[..Self::BINS]
                    .copy_from_slice(&stems[base + Self::BINS..base + Self::BINS * 2]);
                self.imaginary[0] = 0.0;
                self.real[Self::BINS] = 0.0;
                self.imaginary[Self::BINS] = 0.0;
                for bin in 1..Self::BINS {
                    self.real[Self::FFT_SIZE - bin] = self.real[bin];
                    self.imaginary[Self::FFT_SIZE - bin] = -self.imaginary[bin];
                }
                self.fft(true);
                let inv_n = 1.0 / Self::FFT_SIZE as f32;
                let sum = &mut self.overlap[channel];
                for i in 0..Self::FFT_SIZE {
                    sum[start + i] += self.real[i] * tbl.window[i] * inv_n;
                }
            }
        }

        if !self.primed {
            self.primed = true;
            return Ok(false);
        }

        // Include one sample from the next block for interpolation back to the playback rate.
        for i in 0..=Self::BLOCK_FRAMES {
            let pos = Self::CENTER + i;
            let w = self.weights[pos];
            for channel in 0..Self::CHANNELS {
                let sample = self.overlap[channel][pos] / w;
                if !sample.is_finite() {
                    return Err("Non-finite Breeze output".to_string());
                }
                vocals[i * Self::CHANNELS + channel] = sample;
            }
        }
        for sum in &mut self.overlap {
            shift_block(sum);
        }
        shift_block(&mut self.weights);
        Ok(true)
    }

    fn fft(&mut self, inverse: bool) {
        let tbl = tables();
        for i in 0..Self::FFT_SIZE {
            let reversed = tbl.bit_reverse[i];
            if i < reversed {
                self.real.swap(i, reversed);
                self.imaginary.swap(i, reversed);
            }
        }

        let sine = if inverse {
            &tbl.inverse_sine
        } else {
            &tbl.forward_sine
        };
        let mut length = 2;
        while length <= Self::FFT_SIZE {
            let half = length / 2;
            let step = Self::FFT_SIZE / length;
            let mut start = 0;
            while start < Self::FFT_SIZE {
                let mut twiddle = 0;
                for i in start..start + half {
                    let pair = i + half;
                    let cos = tbl.cosine[twiddle];
                    let sin = sine[twiddle];
                    let re = self.real[pair] * cos - self.imaginary[pair] * sin;
                    let im = self.real[pair] * sin + self.imaginary[pair] * cos;
                    self.real[pair] = self.real[i] - re;
                    self.imaginary[pair] = self.imaginary[i] - im;
                    self.real[i] += re;
                    self.imaginary[i] += im;
                    twiddle += step;
                }
                start += length;
            }
            length *= 2;
        }
    }
}

fn shift_block(values: &mut [f32]) {
    let block = BreezeStft::BLOCK_FRAMES;
    let len = values.len();
    values.copy_within(block..len, 0);
    values[len - block..].fill(0.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stft_round_trip_identity_reconstructs_signal() {
        let mut stft = BreezeStft::new();
        let mut spectrum = vec![0.0f32; 8 * 4 * BreezeStft::BINS];
        let mut stems = vec![0.0f32; 8 * 16 * BreezeStft::BINS];
        let mut vocals = vec![0.0f32; (BreezeStft::BLOCK_FRAMES + 1) * BreezeStft::CHANNELS];

        // Generate 3 blocks of a stereo sine wave (440 Hz L, 880 Hz R)
        let total_frames = BreezeStft::BLOCK_FRAMES * 3 + BreezeStft::HOP_SIZE;
        let mut signal = vec![0.0f32; total_frames * 2];
        for i in 0..total_frames {
            let t = i as f64 / BreezeStft::SAMPLE_RATE as f64;
            signal[i * 2] = (2.0 * PI * 440.0 * t).sin() as f32 * 0.5;
            signal[i * 2 + 1] = (2.0 * PI * 880.0 * t).sin() as f32 * 0.5;
        }

        let mut synthesized = Vec::new();
        for blk in 0..3 {
            let start = blk * BreezeStft::BLOCK_FRAMES * 2;
            let end = start + BreezeStft::BLOCK_FRAMES * 2;
            let la_end = end + BreezeStft::HOP_SIZE * 2;
            stft.analyze(&signal[start..end], &signal[end..la_end], &mut spectrum);
            // Copy spectrum planes into stem 0 of stems buffer
            stems.fill(0.0);
            for hop in 0..BreezeStft::HOPS_PER_BLOCK {
                let src = hop * 4 * BreezeStft::BINS;
                let dst = hop * 16 * BreezeStft::BINS;
                stems[dst..dst + 4 * BreezeStft::BINS]
                    .copy_from_slice(&spectrum[src..src + 4 * BreezeStft::BINS]);
            }
            let ready = stft.synthesize_vocals(&stems, &mut vocals).unwrap();
            if ready {
                synthesized.extend_from_slice(&vocals[..BreezeStft::BLOCK_FRAMES * 2]);
            }
        }
        assert_eq!(synthesized.len(), BreezeStft::BLOCK_FRAMES * 2 * 2);
        // After warm-up block, reconstructed signal should closely match block 1
        let block1_start = BreezeStft::BLOCK_FRAMES * 2;
        let mut max_err = 0.0f32;
        for i in 0..(BreezeStft::BLOCK_FRAMES * 2) {
            let err =
                (synthesized[BreezeStft::BLOCK_FRAMES * 2 + i] - signal[block1_start + i]).abs();
            max_err = max_err.max(err);
        }
        assert!(
            max_err < 1e-3,
            "max STFT round-trip error too high: {max_err}"
        );
    }
}
