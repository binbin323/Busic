use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Interleaved stereo `f32` ring buffer bridging the decoder thread and the real-time audio callback.
pub struct AudioRingBuffer {
    inner: Mutex<RingInner>,
    playing: AtomicBool,
    frames_consumed: AtomicU64,
    volume_bits: AtomicU64,
}

struct RingInner {
    buf: Vec<f32>,
    read_pos: usize,
    write_pos: usize,
    len: usize,
}

impl AudioRingBuffer {
    pub fn new(capacity_frames: usize) -> Arc<Self> {
        let cap_samples = capacity_frames.max(4096) * 2;
        Arc::new(Self {
            inner: Mutex::new(RingInner {
                buf: vec![0.0; cap_samples],
                read_pos: 0,
                write_pos: 0,
                len: 0,
            }),
            playing: AtomicBool::new(false),
            frames_consumed: AtomicU64::new(0),
            volume_bits: AtomicU64::new(1.0f32.to_bits() as u64),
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
            .store(volume.clamp(0.0, 1.0).to_bits() as u64, Ordering::Relaxed);
    }

    pub fn volume(&self) -> f32 {
        f32::from_bits(self.volume_bits.load(Ordering::Relaxed) as u32)
    }

    pub fn frames_consumed(&self) -> u64 {
        self.frames_consumed.load(Ordering::Acquire)
    }

    pub fn reset_consumed(&self, frames: u64) {
        self.frames_consumed.store(frames, Ordering::Release);
    }

    pub fn clear(&self) {
        if let Ok(mut g) = self.inner.lock() {
            g.read_pos = 0;
            g.write_pos = 0;
            g.len = 0;
        }
    }

    pub fn available_frames_to_write(&self) -> usize {
        self.inner
            .lock()
            .map(|g| (g.buf.len() - g.len) / 2)
            .unwrap_or(0)
    }

    pub fn buffered_frames(&self) -> usize {
        self.inner.lock().map(|g| g.len / 2).unwrap_or(0)
    }

    /// Writes as many stereo interleaved samples as fit; returns number of f32 samples written (always even).
    pub fn push_stereo(&self, samples: &[f32]) -> usize {
        let even_len = samples.len() & !1;
        if even_len == 0 {
            return 0;
        }
        let Ok(mut g) = self.inner.lock() else {
            return 0;
        };
        let cap = g.buf.len();
        let free = (cap - g.len) & !1;
        let to_write = even_len.min(free);
        if to_write == 0 {
            return 0;
        }
        let first = (cap - g.write_pos).min(to_write);
        let wp = g.write_pos;
        g.buf[wp..wp + first].copy_from_slice(&samples[..first]);
        let rem = to_write - first;
        if rem > 0 {
            g.buf[..rem].copy_from_slice(&samples[first..to_write]);
        }
        g.write_pos = (wp + to_write) % cap;
        g.len += to_write;
        to_write
    }

    /// Real-time callback read: fills `out` (interleaved with `channels` channels) without blocking.
    pub fn pull_interleaved(&self, out: &mut [f32], channels: usize) {
        if !self.is_playing() || channels == 0 {
            out.fill(0.0);
            return;
        }
        let vol = self.volume();
        let Ok(mut g) = self.inner.try_lock() else {
            out.fill(0.0);
            return;
        };
        let frames_needed = out.len() / channels;
        let avail_frames = g.len / 2;
        let frames_to_read = frames_needed.min(avail_frames);
        let cap = g.buf.len();

        for frame in 0..frames_to_read {
            let l = g.buf[g.read_pos] * vol;
            let r_idx = (g.read_pos + 1) % cap;
            let r = g.buf[r_idx] * vol;
            g.read_pos = (g.read_pos + 2) % cap;

            let base = frame * channels;
            match channels {
                1 => out[base] = (l + r) * 0.5,
                2 => {
                    out[base] = l;
                    out[base + 1] = r;
                }
                n => {
                    out[base] = l;
                    out[base + 1] = r;
                    for c in 2..n {
                        out[base + c] = 0.0;
                    }
                }
            }
        }
        g.len -= frames_to_read * 2;
        if frames_to_read < frames_needed {
            out[frames_to_read * channels..].fill(0.0);
        }
        if frames_to_read > 0 {
            self.frames_consumed
                .fetch_add(frames_to_read as u64, Ordering::Release);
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
            let ring = AudioRingBuffer::new(preferred_sample_rate.max(44_100) as usize);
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
            let ring = AudioRingBuffer::new(preferred_sample_rate.max(48_000) as usize);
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
