//! Pure-Rust audio frontend for AutoMix ONNX models and DSP fallbacks.
//!
//! Includes:
//! - Windowed-sinc anti-aliased mono resampling to 22,050 Hz.
//! - Radix-2 1024-point FFT and 128-band Slaney log-mel spectrogram matching
//!   `CPJKU/beat_this` (`LogMelSpect`: `sr=22050, n_fft=1024, hop=441, f_min=30,
//!   f_max=11000, n_mels=128, mel_scale="slaney", norm=None,
//!   normalized="frame_length", power=1, log1p(1000 * x)`).
//! - Lightweight spectral-flux onset and 12-bin chroma extractors used when
//!   ONNX Runtime or model assets are unavailable.

use std::f64::consts::PI;
use std::sync::OnceLock;

pub const ANALYSIS_SAMPLE_RATE: u32 = 22_050;
pub const MEL_FFT_SIZE: usize = 1024;
pub const MEL_BINS: usize = MEL_FFT_SIZE / 2 + 1;
pub const MEL_HOP_SIZE: usize = 441;
pub const MEL_BANDS: usize = 128;
pub const MEL_FPS: f64 = ANALYSIS_SAMPLE_RATE as f64 / MEL_HOP_SIZE as f64; // 50.0 fps
pub const MAX_BEAT_THIS_FRAMES: usize = 1400; // <= 1500 model limit (~28 s)

struct FftTables1024 {
    bit_reverse: [usize; MEL_FFT_SIZE],
    window: [f32; MEL_FFT_SIZE],
    cosine: [f32; MEL_FFT_SIZE / 2],
    sine: [f32; MEL_FFT_SIZE / 2],
}

struct SparseMelBand {
    start_bin: usize,
    weights: Vec<f32>,
}

static FFT_TABLES: OnceLock<FftTables1024> = OnceLock::new();
static MEL_FILTERBANK: OnceLock<Vec<SparseMelBand>> = OnceLock::new();
static RESAMP_44K_TO_22K: OnceLock<SincTable> = OnceLock::new();
static RESAMP_48K_TO_22K: OnceLock<SincTable> = OnceLock::new();

fn fft_tables() -> &'static FftTables1024 {
    FFT_TABLES.get_or_init(|| {
        let mut bit_reverse = [0usize; MEL_FFT_SIZE];
        let mut window = [0.0f32; MEL_FFT_SIZE];
        for i in 0..MEL_FFT_SIZE {
            // 1024 = 2^10, so shift right by 32 - 10 = 22 bits.
            bit_reverse[i] = ((i as u32).reverse_bits() >> 22) as usize;
            window[i] = (0.5 - 0.5 * (2.0 * PI * i as f64 / MEL_FFT_SIZE as f64).cos()) as f32;
        }
        let mut cosine = [0.0f32; MEL_FFT_SIZE / 2];
        let mut sine = [0.0f32; MEL_FFT_SIZE / 2];
        for i in 0..MEL_FFT_SIZE / 2 {
            let angle = 2.0 * PI * i as f64 / MEL_FFT_SIZE as f64;
            cosine[i] = angle.cos() as f32;
            sine[i] = (-angle).sin() as f32;
        }
        FftTables1024 {
            bit_reverse,
            window,
            cosine,
            sine,
        }
    })
}

fn hz_to_mel_slaney(hz: f64) -> f64 {
    let f_sp = 200.0 / 3.0;
    let min_log_hz = 1000.0;
    if hz < min_log_hz {
        hz / f_sp
    } else {
        let min_log_mel = min_log_hz / f_sp;
        let logstep = 6.4_f64.ln() / 27.0;
        min_log_mel + (hz / min_log_hz).ln() / logstep
    }
}

fn mel_to_hz_slaney(mel: f64) -> f64 {
    let f_sp = 200.0 / 3.0;
    let min_log_hz = 1000.0;
    let min_log_mel = min_log_hz / f_sp;
    if mel < min_log_mel {
        mel * f_sp
    } else {
        let logstep = 6.4_f64.ln() / 27.0;
        min_log_hz * (logstep * (mel - min_log_mel)).exp()
    }
}

fn mel_filterbank() -> &'static [SparseMelBand] {
    MEL_FILTERBANK.get_or_init(|| {
        let f_min = 30.0_f64;
        let f_max = 11_000.0_f64;
        let m_min = hz_to_mel_slaney(f_min);
        let m_max = hz_to_mel_slaney(f_max);
        let n_pts = MEL_BANDS + 2;
        let mut f_pts = Vec::with_capacity(n_pts);
        for i in 0..n_pts {
            let m = m_min + (m_max - m_min) * (i as f64) / ((n_pts - 1) as f64);
            f_pts.push(mel_to_hz_slaney(m));
        }

        let nyquist = ANALYSIS_SAMPLE_RATE as f64 * 0.5;
        let mut bands = Vec::with_capacity(MEL_BANDS);
        for b in 0..MEL_BANDS {
            let f_left = f_pts[b];
            let f_center = f_pts[b + 1];
            let f_right = f_pts[b + 2];
            let d_left = (f_center - f_left).max(1e-12);
            let d_right = (f_right - f_center).max(1e-12);

            let mut start_bin = MEL_BINS;
            let mut weights = Vec::new();
            for bin in 0..MEL_BINS {
                let freq = nyquist * (bin as f64) / ((MEL_BINS - 1) as f64);
                let down = (freq - f_left) / d_left;
                let up = (f_right - freq) / d_right;
                let w = down.min(up);
                if w > 0.0 {
                    if start_bin == MEL_BINS {
                        start_bin = bin;
                    }
                    weights.push(w as f32);
                } else if start_bin != MEL_BINS {
                    break;
                }
            }
            if start_bin == MEL_BINS {
                start_bin = 0;
            }
            bands.push(SparseMelBand { start_bin, weights });
        }
        bands
    })
}

/// Reflect index matching PyTorch/NumPy `mode="reflect"` (without repeating edge samples).
#[inline]
fn reflect_index(idx: isize, len: usize) -> usize {
    if len <= 1 {
        return 0;
    }
    let period = 2 * (len as isize - 1);
    let mut r = idx.rem_euclid(period);
    if r >= len as isize {
        r = period - r;
    }
    r as usize
}

pub fn fft_1024_magnitude(
    real: &mut [f32; MEL_FFT_SIZE],
    imag: &mut [f32; MEL_FFT_SIZE],
    mag: &mut [f32; MEL_BINS],
) {
    let tbl = fft_tables();
    for i in 0..MEL_FFT_SIZE {
        let rev = tbl.bit_reverse[i];
        if i < rev {
            real.swap(i, rev);
            imag.swap(i, rev);
        }
    }

    let mut length = 2usize;
    while length <= MEL_FFT_SIZE {
        let half = length / 2;
        let step = MEL_FFT_SIZE / length;
        let mut start = 0usize;
        while start < MEL_FFT_SIZE {
            let mut tw = 0usize;
            for i in start..start + half {
                let pair = i + half;
                let c = tbl.cosine[tw];
                let s = tbl.sine[tw];
                let re = real[pair] * c - imag[pair] * s;
                let im = real[pair] * s + imag[pair] * c;
                real[pair] = real[i] - re;
                imag[pair] = imag[i] - im;
                real[i] += re;
                imag[i] += im;
                tw += step;
            }
            start += length;
        }
        length *= 2;
    }

    for k in 0..MEL_BINS {
        mag[k] = (real[k] * real[k] + imag[k] * imag[k]).sqrt();
    }
}

/// Computes Beat This! log-mel spectrogram as a flat row-major `[frames, 128]` tensor.
pub fn compute_beat_this_logmel(mono_22k: &[f32]) -> (Vec<f32>, usize) {
    if mono_22k.is_empty() {
        return (Vec::new(), 0);
    }
    let tbl = fft_tables();
    let fb = mel_filterbank();
    let pad = (MEL_FFT_SIZE / 2) as isize;
    let total_frames = (1 + mono_22k.len() / MEL_HOP_SIZE).min(MAX_BEAT_THIS_FRAMES);
    let mut out = vec![0.0f32; total_frames * MEL_BANDS];
    let mut real = [0.0f32; MEL_FFT_SIZE];
    let mut imag = [0.0f32; MEL_FFT_SIZE];
    let mut mag = [0.0f32; MEL_BINS];
    let inv_sqrt_n = 1.0f32 / (MEL_FFT_SIZE as f32).sqrt();
    let len = mono_22k.len();

    for frame in 0..total_frames {
        let origin = (frame * MEL_HOP_SIZE) as isize - pad;
        for i in 0..MEL_FFT_SIZE {
            let idx = origin + i as isize;
            let sample = if idx >= 0 && (idx as usize) < len {
                mono_22k[idx as usize]
            } else {
                mono_22k[reflect_index(idx, len)]
            };
            real[i] = sample * tbl.window[i];
            imag[i] = 0.0;
        }
        fft_1024_magnitude(&mut real, &mut imag, &mut mag);
        for m in &mut mag {
            *m *= inv_sqrt_n;
        }
        let row = &mut out[frame * MEL_BANDS..(frame + 1) * MEL_BANDS];
        for (b, band) in fb.iter().enumerate() {
            let mut sum = 0.0f32;
            let start = band.start_bin;
            for (k, &w) in band.weights.iter().enumerate() {
                sum += mag[start + k] * w;
            }
            row[b] = (1000.0 * sum).ln_1p();
        }
    }

    (out, total_frames)
}

/// Computes positive log-compressed spectral flux (50 fps) and a mean 12-bin chroma vector
/// (C=0, C#=1, ..., B=11) from 22,050 Hz mono audio for pure-Rust DSP fallback analysis.
pub fn compute_flux_and_chroma(mono_22k: &[f32]) -> (Vec<f32>, [f32; 12]) {
    if mono_22k.len() < MEL_FFT_SIZE {
        return (Vec::new(), [0.0; 12]);
    }
    let tbl = fft_tables();
    let frames = 1 + (mono_22k.len() - MEL_FFT_SIZE) / MEL_HOP_SIZE;
    let mut flux = Vec::with_capacity(frames);
    let mut chroma = [0.0f64; 12];
    let mut prev_log = [0.0f32; MEL_BINS];
    let mut real = [0.0f32; MEL_FFT_SIZE];
    let mut imag = [0.0f32; MEL_FFT_SIZE];
    let mut mag = [0.0f32; MEL_BINS];
    let mut chroma_frames = 0usize;

    let bin_hz = ANALYSIS_SAMPLE_RATE as f64 / MEL_FFT_SIZE as f64;
    // Focus flux on bass + mid percussion (60 Hz .. 5000 Hz).
    let flux_lo = ((60.0 / bin_hz).floor() as usize).max(1);
    let flux_hi = ((5000.0 / bin_hz).ceil() as usize).min(MEL_BINS - 1);
    // Focus chroma on harmonic range (80 Hz .. 4000 Hz).
    let chroma_lo = ((80.0 / bin_hz).floor() as usize).max(1);
    let chroma_hi = ((4000.0 / bin_hz).ceil() as usize).min(MEL_BINS - 1);

    for f in 0..frames {
        let start = f * MEL_HOP_SIZE;
        let mut energy = 0.0f32;
        for i in 0..MEL_FFT_SIZE {
            let s = mono_22k[start + i];
            energy += s * s;
            real[i] = s * tbl.window[i];
            imag[i] = 0.0;
        }
        fft_1024_magnitude(&mut real, &mut imag, &mut mag);
        let mut df = 0.0f32;
        for k in flux_lo..=flux_hi {
            let lv = (10.0 * mag[k]).ln_1p();
            let diff = lv - prev_log[k];
            if diff > 0.0 {
                // Slightly emphasize kick/bass bins (< 250 Hz) for stable beat tracking.
                let weight = if k <= 12 { 1.6 } else { 1.0 };
                df += diff * weight;
            }
            prev_log[k] = lv;
        }
        flux.push(df);

        // Skip near-silent frames when aggregating pitch class profile.
        if energy > 1e-4 {
            chroma_frames += 1;
            for k in chroma_lo..=chroma_hi {
                let freq = k as f64 * bin_hz;
                let midi = 69.0 + 12.0 * (freq / 440.0).log2();
                let pc = (midi.round() as i32).rem_euclid(12) as usize;
                let p = mag[k] as f64;
                chroma[pc] += p * p;
            }
        }
    }

    let mut out_chroma = [0.0f32; 12];
    if chroma_frames > 0 {
        let norm = chroma.iter().map(|v| v * v).sum::<f64>().sqrt();
        if norm > 1e-12 {
            for i in 0..12 {
                out_chroma[i] = (chroma[i] / norm) as f32;
            }
        }
    }
    (flux, out_chroma)
}

struct SincTable {
    coeffs: Vec<[f32; Self::TAPS]>,
}

impl SincTable {
    const TAPS: usize = 20;
    const HALF: i32 = (Self::TAPS / 2 - 1) as i32;
    const PHASES: usize = 128;

    fn new(in_rate: u32, out_rate: u32) -> Self {
        let cutoff = (out_rate as f64 / in_rate.max(1) as f64).min(1.0) * 0.94;
        let mut coeffs = Vec::with_capacity(Self::PHASES);
        for p in 0..Self::PHASES {
            let frac = p as f64 / Self::PHASES as f64;
            let mut weights = [0.0f32; Self::TAPS];
            let mut sum = 0.0f32;
            for (tap, w) in weights.iter_mut().enumerate() {
                let offset = tap as f64 - Self::HALF as f64 - frac;
                let angle = PI * offset;
                let sinc = if angle.abs() < 1e-12 {
                    cutoff
                } else {
                    (angle * cutoff).sin() / angle
                };
                let win = 0.5 + 0.5 * (angle / (Self::TAPS as f64 * 0.5)).cos();
                let val = (sinc * win) as f32;
                *w = val;
                sum += val;
            }
            if sum.abs() > 1e-9 {
                for w in &mut weights {
                    *w /= sum;
                }
            }
            coeffs.push(weights);
        }
        Self { coeffs }
    }

    fn resample(&self, input: &[f32], in_rate: u32, out_rate: u32) -> Vec<f32> {
        let out_len = ((input.len() as u128 * out_rate as u128) / in_rate as u128) as usize;
        if out_len == 0 {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(out_len);
        let step = in_rate as f64 / out_rate as f64;
        let max_idx = input.len() as i32 - 1;
        for i in 0..out_len {
            let pos = i as f64 * step;
            let center = pos.floor() as i32;
            let frac = pos - center as f64;
            let phase_idx = ((frac * Self::PHASES as f64) as usize).min(Self::PHASES - 1);
            let weights = &self.coeffs[phase_idx];
            let mut acc = 0.0f32;
            for (tap, &w) in weights.iter().enumerate() {
                let idx = (center - Self::HALF + tap as i32).clamp(0, max_idx) as usize;
                acc += input[idx] * w;
            }
            out.push(acc);
        }
        out
    }
}

/// Resamples a mono signal to `out_rate` using a Hann-windowed 20-tap sinc filter
/// to avoid aliasing when downsampling 44.1/48/96 kHz audio to 22,050 Hz.
pub fn resample_mono_sinc(input: &[f32], in_rate: u32, out_rate: u32) -> Vec<f32> {
    if input.is_empty() || in_rate == 0 || out_rate == 0 {
        return Vec::new();
    }
    if in_rate == out_rate {
        return input.to_vec();
    }
    match (in_rate, out_rate) {
        (44_100, ANALYSIS_SAMPLE_RATE) => RESAMP_44K_TO_22K
            .get_or_init(|| SincTable::new(44_100, ANALYSIS_SAMPLE_RATE))
            .resample(input, in_rate, out_rate),
        (48_000, ANALYSIS_SAMPLE_RATE) => RESAMP_48K_TO_22K
            .get_or_init(|| SincTable::new(48_000, ANALYSIS_SAMPLE_RATE))
            .resample(input, in_rate, out_rate),
        _ => SincTable::new(in_rate, out_rate).resample(input, in_rate, out_rate),
    }
}

/// Downmixes interleaved stereo `f32` samples and resamples to 22,050 Hz mono.
pub fn stereo_to_mono_22k(stereo: &[f32], in_rate: u32) -> Vec<f32> {
    let frames = stereo.len() / 2;
    if frames == 0 {
        return Vec::new();
    }
    let mut mono = Vec::with_capacity(frames);
    for chunk in stereo.chunks_exact(2) {
        mono.push((chunk[0] + chunk[1]) * 0.5);
    }
    resample_mono_sinc(&mono, in_rate, ANALYSIS_SAMPLE_RATE)
}
