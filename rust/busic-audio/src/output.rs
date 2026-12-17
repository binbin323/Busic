use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

/// Wait-free single-producer single-consumer (SPSC) interleaved stereo `f32` ring buffer
/// bridging `AudioWorker` and the real-time AAudio / cpal output callback with zero mutex
/// contention (preventing priority-inversion silence dropouts during AutoMix transitions).
pub struct AudioRingBuffer {
    buf: Box<[AtomicU32]>,
    cap_samples: u64,
    read_idx: AtomicU64,
    write_idx: AtomicU64,
    clear_target: AtomicU64,
    playing: AtomicBool,
    frames_consumed: AtomicU64,
    underrun_count: AtomicU64,
    volume_bits: AtomicU32,
}

impl AudioRingBuffer {
    pub fn new(capacity_frames: usize) -> Arc<Self> {
        let cap_samples = capacity_frames.max(4096) * 2;
        let mut vec = Vec::with_capacity(cap_samples);
        vec.resize_with(cap_samples, || AtomicU32::new(0));
        Arc::new(Self {
            buf: vec.into_boxed_slice(),
            cap_samples: cap_samples as u64,
            read_idx: AtomicU64::new(0),
            write_idx: AtomicU64::new(0),
            clear_target: AtomicU64::new(0),
            playing: AtomicBool::new(false),
            frames_consumed: AtomicU64::new(0),
            underrun_count: AtomicU64::new(0),
            volume_bits: AtomicU32::new(1.0f32.to_bits()),
        })
    }

    pub fn set_playing(&self, playing: bool) {
        self.playing.store(playing, Ordering::Release);
    }

    pub fn is_playing(&self) -> bool {
        self.playing.load(Ordering::Acquire)
    }

    pub fn set_volume(&self, volume: f32) {
        self.volume_bits
            .store(volume.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    pub fn volume(&self) -> f32 {
        f32::from_bits(self.volume_bits.load(Ordering::Relaxed))
    }

    pub fn frames_consumed(&self) -> u64 {
        self.frames_consumed.load(Ordering::Acquire)
    }

    pub fn reset_consumed(&self, frames: u64) {
        self.frames_consumed.store(frames, Ordering::Release);
    }

    pub fn underrun_count(&self) -> u64 {
        self.underrun_count.load(Ordering::Relaxed)
    }

    /// Producer-side logical clear; the consumer snaps `read_idx` forward to `clear_target`
    /// on its next callback without blocking or racing on in-flight reads.
    pub fn clear(&self) {
        let w = self.write_idx.load(Ordering::Relaxed);
        self.clear_target.store(w, Ordering::Release);
    }

    pub fn available_frames_to_write(&self) -> usize {
        let w = self.write_idx.load(Ordering::Relaxed);
        let r = self.read_idx.load(Ordering::Acquire);
        (self.cap_samples.saturating_sub(w.saturating_sub(r)) / 2) as usize
    }

    pub fn buffered_frames(&self) -> usize {
        let w = self.write_idx.load(Ordering::Acquire);
        let r = self
            .read_idx
            .load(Ordering::Acquire)
            .max(self.clear_target.load(Ordering::Acquire));
        (w.saturating_sub(r) / 2) as usize
    }

    /// Writes as many stereo interleaved samples as fit; returns number of `f32` samples written (always even).
    pub fn push_stereo(&self, samples: &[f32]) -> usize {
        let even_len = samples.len() & !1;
        if even_len == 0 {
            return 0;
        }
        let w = self.write_idx.load(Ordering::Relaxed);
        let r = self.read_idx.load(Ordering::Acquire);
        let free = (self.cap_samples.saturating_sub(w.saturating_sub(r)) as usize) & !1;
        let to_write = even_len.min(free);
        if to_write == 0 {
            return 0;
        }
        let cap = self.buf.len();
        let mut wp = (w % self.cap_samples) as usize;
        for &s in &samples[..to_write] {
            self.buf[wp].store(s.to_bits(), Ordering::Relaxed);
            wp += 1;
            if wp == cap {
                wp = 0;
            }
        }
        self.write_idx.store(w + to_write as u64, Ordering::Release);
        to_write
    }

    /// Real-time wait-free callback read: fills `out` (interleaved with `channels` channels).
    pub fn pull_interleaved(&self, out: &mut [f32], channels: usize) {
        let mut r = self.read_idx.load(Ordering::Relaxed);
        let ct = self.clear_target.load(Ordering::Acquire);
        if ct > r {
            r = ct;
            self.read_idx.store(r, Ordering::Release);
        }
        if !self.is_playing() || channels == 0 {
            out.fill(0.0);
            return;
        }
        let w = self.write_idx.load(Ordering::Acquire);
        let frames_needed = out.len() / channels;
        let avail_frames = (w.saturating_sub(r) / 2) as usize;
        let frames_to_read = frames_needed.min(avail_frames);
        let vol = self.volume();
        let cap = self.buf.len();
        let mut rp = (r % self.cap_samples) as usize;

        for frame in 0..frames_to_read {
            let l = f32::from_bits(self.buf[rp].load(Ordering::Relaxed)) * vol;
            rp += 1;
            if rp == cap {
                rp = 0;
            }
            let r_sample = f32::from_bits(self.buf[rp].load(Ordering::Relaxed)) * vol;
            rp += 1;
            if rp == cap {
                rp = 0;
            }

            let base = frame * channels;
            match channels {
                1 => out[base] = (l + r_sample) * 0.5,
                2 => {
                    out[base] = l;
                    out[base + 1] = r_sample;
                }
                n => {
                    out[base] = l;
                    out[base + 1] = r_sample;
                    for c in 2..n {
                        out[base + c] = 0.0;
                    }
                }
            }
        }
        if frames_to_read > 0 {
            self.read_idx
                .store(r + (frames_to_read * 2) as u64, Ordering::Release);
            self.frames_consumed
                .fetch_add(frames_to_read as u64, Ordering::Release);
        }
        if frames_to_read < frames_needed {
            out[frames_to_read * channels..].fill(0.0);
            self.underrun_count.fetch_add(1, Ordering::Relaxed);
        }
    }
}

#[cfg(target_os = "android")]
mod platform {
    use std::ffi::c_void;
    use std::sync::Arc;

    use ndk::audio::{
        AudioCallbackResult, AudioContentType, AudioDirection, AudioFormat, AudioPerformanceMode,
        AudioSharingMode, AudioStream, AudioStreamBuilder, AudioUsage,
    };

    use super::AudioRingBuffer;

    pub struct AudioOutput {
        stream: AudioStream,
        sample_rate: u32,
        ring: Arc<AudioRingBuffer>,
    }

    impl AudioOutput {
        pub fn open(preferred_sample_rate: u32) -> Result<Self, String> {
            let ring = AudioRingBuffer::new((preferred_sample_rate.max(48_000) as usize * 3) / 2);
            let cb_ring = Arc::clone(&ring);

            let mut builder = AudioStreamBuilder::new()
                .map_err(|e| format!("AAudio builder failed: {e}"))?
                .direction(AudioDirection::Output)
                .format(AudioFormat::PCM_Float)
                .channel_count(2)
                .usage(AudioUsage::Media)
                .content_type(AudioContentType::Music)
                .sharing_mode(AudioSharingMode::Shared)
                .performance_mode(AudioPerformanceMode::None)
                .data_callback(Box::new(
                    move |_stream, audio_data: *mut c_void, num_frames: i32| {
                        if num_frames <= 0 || audio_data.is_null() {
                            return AudioCallbackResult::Continue;
                        }
                        let samples = unsafe {
                            std::slice::from_raw_parts_mut(
                                audio_data as *mut f32,
                                (num_frames as usize) * 2,
                            )
                        };
                        cb_ring.pull_interleaved(samples, 2);
                        AudioCallbackResult::Continue
                    },
                ));

            if preferred_sample_rate >= 8_000 && preferred_sample_rate <= 192_000 {
                builder = builder.sample_rate(preferred_sample_rate as i32);
            }

            let stream = builder
                .open_stream()
                .map_err(|e| format!("AAudio open_stream failed: {e}"))?;
            let actual_rate = stream.sample_rate().max(44_100) as u32;
            stream
                .request_start()
                .map_err(|e| format!("AAudio request_start failed: {e}"))?;

            Ok(Self {
                stream,
                sample_rate: actual_rate,
                ring,
            })
        }

        pub fn sample_rate(&self) -> u32 {
            self.sample_rate
        }

        pub fn ring(&self) -> &Arc<AudioRingBuffer> {
            &self.ring
        }

        pub fn ensure_started(&self) {
            let _ = self.stream.request_start();
        }
    }
}

#[cfg(not(target_os = "android"))]
mod platform {
    use std::sync::Arc;

    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::{Sample, SampleFormat, Stream};

    use super::AudioRingBuffer;

    pub struct AudioOutput {
        _stream: Option<Stream>,
        sample_rate: u32,
        ring: Arc<AudioRingBuffer>,
    }

    impl AudioOutput {
        pub fn open(preferred_sample_rate: u32) -> Result<Self, String> {
            let ring = AudioRingBuffer::new((preferred_sample_rate.max(48_000) as usize * 3) / 2);
            let host = cpal::default_host();
            let Some(device) = host.default_output_device() else {
                log::warn!("No default audio output device; running in silent fallback mode");
                return Ok(Self {
                    _stream: None,
                    sample_rate: preferred_sample_rate.max(44_100),
                    ring,
                });
            };
            let supported = device
                .default_output_config()
                .map_err(|e| format!("cpal default_output_config failed: {e}"))?;
            let sample_rate = supported.sample_rate();
            let channels = supported.channels() as usize;
            let sample_format = supported.sample_format();
            let config: cpal::StreamConfig = supported.into();

            let err_fn = |err| log::warn!("Audio output stream error: {err}");
            let cb_ring = Arc::clone(&ring);

            let stream = match sample_format {
                SampleFormat::F32 => device.build_output_stream(
                    config,
                    move |data: &mut [f32], _| cb_ring.pull_interleaved(data, channels),
                    err_fn,
                    None,
                ),
                SampleFormat::I16 => {
                    let mut tmp = Vec::<f32>::new();
                    device.build_output_stream(
                        config,
                        move |data: &mut [i16], _| {
                            tmp.resize(data.len(), 0.0);
                            cb_ring.pull_interleaved(&mut tmp, channels);
                            for (dst, &src) in data.iter_mut().zip(tmp.iter()) {
                                *dst = i16::from_sample(src.clamp(-1.0, 1.0));
                            }
                        },
                        err_fn,
                        None,
                    )
                }
                SampleFormat::U16 => {
                    let mut tmp = Vec::<f32>::new();
                    device.build_output_stream(
                        config,
                        move |data: &mut [u16], _| {
                            tmp.resize(data.len(), 0.0);
                            cb_ring.pull_interleaved(&mut tmp, channels);
                            for (dst, &src) in data.iter_mut().zip(tmp.iter()) {
                                *dst = u16::from_sample(src.clamp(-1.0, 1.0));
                            }
                        },
                        err_fn,
                        None,
                    )
                }
                other => {
                    return Err(format!("Unsupported cpal sample format: {other:?}"));
                }
            }
            .map_err(|e| format!("cpal build_output_stream failed: {e}"))?;

            stream
                .play()
                .map_err(|e| format!("cpal stream play failed: {e}"))?;

            Ok(Self {
                _stream: Some(stream),
                sample_rate,
                ring,
            })
        }

        pub fn sample_rate(&self) -> u32 {
            self.sample_rate
        }

        pub fn ring(&self) -> &Arc<AudioRingBuffer> {
            &self.ring
        }

        pub fn ensure_started(&self) {
            if let Some(stream) = &self._stream {
                let _ = stream.play();
            }
        }
    }
}

pub use platform::AudioOutput;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_free_ring_wraps_clears_and_counts_underruns() {
        let ring = AudioRingBuffer::new(4096);
        ring.set_playing(true);

        // Push & pull across wrap-around boundary.
        let chunk: Vec<f32> = (0..6000).map(|i| (i as f32) * 0.0001).collect();
        assert_eq!(ring.push_stereo(&chunk), 6000);
        assert_eq!(ring.buffered_frames(), 3000);
        let mut out = vec![0.0f32; 4000];
        ring.pull_interleaved(&mut out, 2);
        assert!((out[0] - chunk[0]).abs() < 1e-6);
        assert!((out[3999] - chunk[3999]).abs() < 1e-6);
        assert_eq!(ring.underrun_count(), 0);

        // Logical clear drops remaining 1000 frames; subsequent push is read cleanly.
        ring.clear();
        assert_eq!(ring.buffered_frames(), 0);
        let fresh = vec![0.25f32; 400];
        assert_eq!(ring.push_stereo(&fresh), 400);
        let mut out2 = vec![0.0f32; 600];
        ring.pull_interleaved(&mut out2, 2);
        assert!((out2[0] - 0.25).abs() < 1e-6);
        assert!((out2[399] - 0.25).abs() < 1e-6);
        assert_eq!(out2[400], 0.0);
        assert_eq!(ring.underrun_count(), 1);
    }
}
