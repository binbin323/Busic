use std::fs::File;
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use busic_core::http::shared_agent;
use symphonia::core::codecs::CodecParameters;
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::{MediaSource, MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::{Time, TimeBase};

const STREAM_UA: &str = "Mozilla/5.0 (Linux; Android 14; Busic) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/128.0.0.0 Mobile Safari/537.36";

pub enum AudioInput {
    FilePath(PathBuf),
    OpenFile {
        file: File,
        ext_hint: Option<String>,
    },
    HttpUrl {
        url: String,
        ext_hint: Option<String>,
    },
    Memory {
        bytes: Vec<u8>,
        ext_hint: Option<String>,
    },
}

pub enum DecodeStep {
    Frames { position_ms: i64 },
    Eof,
}

pub struct DecodedStreamInfo {
    pub sample_rate: u32,
    pub channels: u16,
    pub duration_ms: i64,
    pub format_badge: String,
}

pub struct BusicDecoder {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn symphonia::core::codecs::audio::AudioDecoder>,
    track_id: u32,
    time_base: Option<TimeBase>,
    pub info: DecodedStreamInfo,
    scratch: Vec<f32>,
    last_position_ms: i64,
}

impl BusicDecoder {
    pub fn open(input: AudioInput) -> Result<Self, String> {
        let mut hint = Hint::new();
        let source: Box<dyn MediaSource> = match input {
            AudioInput::FilePath(path) => {
                if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                    hint.with_extension(ext);
                }
                let file = File::open(&path)
                    .map_err(|e| format!("Failed to open audio file {}: {e}", path.display()))?;
                Box::new(file)
            }
            AudioInput::OpenFile { file, ext_hint } => {
                if let Some(ext) = ext_hint.as_deref().filter(|s| !s.is_empty()) {
                    hint.with_extension(ext);
                }
                Box::new(file)
            }
            AudioInput::HttpUrl { url, ext_hint } => {
                if let Some(ext) = ext_hint
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .or_else(|| guess_ext_from_url(&url))
                {
                    hint.with_extension(ext);
                }
                let http_src = HttpMediaSource::open(&url)?;
                if let Some(ct) = &http_src.content_type {
                    hint.mime_type(ct);
                }
                Box::new(http_src)
            }
            AudioInput::Memory { bytes, ext_hint } => {
                if let Some(ext) = ext_hint.as_deref().filter(|s| !s.is_empty()) {
                    hint.with_extension(ext);
                }
                Box::new(Cursor::new(bytes))
            }
        };

        let mss = MediaSourceStream::new(source, MediaSourceStreamOptions::default());
        let format = symphonia::default::get_probe()
            .probe(
                &hint,
                mss,
                FormatOptions::default(),
                MetadataOptions::default(),
            )
            .map_err(|e| format!("Unsupported or invalid audio format: {e}"))?;

        let track = format
            .default_track(TrackType::Audio)
            .or_else(|| format.first_track(TrackType::Audio))
            .ok_or_else(|| "No audio track found in media".to_string())?;

        let track_id = track.id;
        let time_base = track.time_base;
        let audio_params = match &track.codec_params {
            Some(CodecParameters::Audio(params)) => params.clone(),
            _ => return Err("Audio track missing codec parameters".to_string()),
        };

        let duration_ms = track
            .duration
            .zip(time_base)
            .map(|(dur, tb)| time_to_ms(tb.calc_duration_saturating(dur)))
            .or_else(|| {
                let info = format.media_info();
                info.duration
                    .zip(info.time_base)
                    .map(|(dur, tb)| time_to_ms(tb.calc_duration_saturating(dur)))
            })
            .unwrap_or(0);

        let sample_rate = audio_params.sample_rate.unwrap_or(44_100);
        let channels = audio_params
            .channels
            .as_ref()
            .map(|c| c.count() as u16)
            .unwrap_or(2)
            .max(1);
        let format_badge = format_badge_from_format(format.format_info().short_name);

        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(&audio_params, &AudioDecoderOptions::default())
            .map_err(|e| format!("Unsupported audio codec: {e}"))?;

        Ok(Self {
            format,
            decoder,
            track_id,
            time_base,
            info: DecodedStreamInfo {
                sample_rate,
                channels,
                duration_ms,
                format_badge,
            },
            scratch: Vec::new(),
            last_position_ms: 0,
        })
    }

    pub fn seek_ms(&mut self, position_ms: i64) -> Result<i64, String> {
        let clamped = position_ms.max(0);
        let target = Time::from_millis(clamped);
        let seeked = self
            .format
            .seek(
                SeekMode::Coarse,
                SeekTo::Time {
                    time: target,
                    track_id: Some(self.track_id),
                },
            )
            .map_err(|e| format!("Seek failed: {e}"))?;
        self.decoder.reset();
        let actual_ms = self
            .time_base
            .and_then(|tb| tb.calc_time(seeked.actual_ts))
            .map(time_to_ms)
            .unwrap_or(clamped);
        self.last_position_ms = actual_ms;
        Ok(actual_ms)
    }

    /// Decodes the next audio packet into interleaved stereo `f32` samples appended to `out`.
    pub fn decode_next_stereo(&mut self, out: &mut Vec<f32>) -> Result<DecodeStep, String> {
        loop {
            let packet = match self.format.next_packet() {
                Ok(Some(pkt)) => pkt,
                Ok(None) => return Ok(DecodeStep::Eof),
                Err(SymphoniaError::IoError(err))
                    if err.kind() == io::ErrorKind::UnexpectedEof =>
                {
                    return Ok(DecodeStep::Eof);
                }
                Err(SymphoniaError::ResetRequired) => {
                    self.decoder.reset();
                    continue;
                }
                Err(err) => return Err(format!("Demux error: {err}")),
            };

            if packet.track_id != self.track_id {
                continue;
            }

            let pts = packet.pts;
            let decoded = match self.decoder.decode(&packet) {
                Ok(buf) => buf,
                Err(SymphoniaError::DecodeError(msg)) => {
                    log::debug!("Skipping corrupt audio packet: {msg}");
                    continue;
                }
                Err(SymphoniaError::IoError(err))
                    if err.kind() == io::ErrorKind::UnexpectedEof =>
                {
                    return Ok(DecodeStep::Eof);
                }
                Err(err) => return Err(format!("Decode error: {err}")),
            };

            let frames = decoded.frames();
            if frames == 0 {
                continue;
            }
            let ch = decoded.num_planes().max(1);
            let sr = decoded.spec().rate();
            if sr > 0 && sr != self.info.sample_rate {
                self.info.sample_rate = sr;
            }

            self.scratch.clear();
            decoded.copy_to_vec_interleaved::<f32>(&mut self.scratch);

            out.reserve(frames * 2);
            match ch {
                1 => {
                    for &s in &self.scratch {
                        out.push(s);
                        out.push(s);
                    }
                }
                2 => {
                    out.extend_from_slice(&self.scratch);
                }
                n => {
                    // Downmix multi-channel audio cleanly using first two channels (FL/FR).
                    for frame in self.scratch.chunks_exact(n) {
                        out.push(frame[0]);
                        out.push(frame[1]);
                    }
                }
            }

            let position_ms = self
                .time_base
                .and_then(|tb| tb.calc_time(pts))
                .map(time_to_ms)
                .unwrap_or_else(|| {
                    self.last_position_ms
                        + (frames as i64 * 1000) / self.info.sample_rate.max(1) as i64
                });
            self.last_position_ms = position_ms.max(0);
            return Ok(DecodeStep::Frames {
                position_ms: self.last_position_ms,
            });
        }
    }
}

fn time_to_ms(t: Time) -> i64 {
    t.as_secs_f64().mul_add(1000.0, 0.0).round().max(0.0) as i64
}

fn format_badge_from_format(short_name: &str) -> String {
    match short_name.to_ascii_lowercase().as_str() {
        "flac" => "FLAC".to_string(),
        "mp3" | "mpa" | "mp2" | "mp1" => "MP3".to_string(),
        "isomp4" | "mp4" | "m4a" | "mov" => "M4A".to_string(),
        "adts" | "aac" => "AAC".to_string(),
        "wav" | "wave" => "WAV".to_string(),
        "ogg" => "OGG".to_string(),
        "mkv" | "webm" => "WEBM".to_string(),
        "aiff" => "AIFF".to_string(),
        "caf" => "CAF".to_string(),
        other => other.to_ascii_uppercase(),
    }
}

pub fn guess_ext_from_url(url: &str) -> Option<&'static str> {
    let clean = url.split(['?', '#']).next().unwrap_or(url);
    let ext = Path::new(clean)
        .extension()
        .and_then(|e| e.to_str())?
        .to_ascii_lowercase();
    match ext.as_str() {
        "flac" => Some("flac"),
        "mp3" => Some("mp3"),
        "m4a" | "mp4" => Some("m4a"),
        "aac" => Some("aac"),
        "wav" => Some("wav"),
        "ogg" | "oga" => Some("ogg"),
        "webm" | "mka" | "mkv" => Some("mkv"),
        "aif" | "aiff" => Some("aiff"),
        "caf" => Some("caf"),
        _ => None,
    }
}

/// Seekable HTTP/HTTPS `MediaSource` backed by prefix cache + HTTP Range requests.
struct HttpMediaSource {
    url: String,
    byte_len: Option<u64>,
    accept_ranges: bool,
    pub content_type: Option<String>,
    pos: u64,
    /// Prefix bytes cached from offset 0 so format probing & rewind stay instant.
    prefix_cache: Vec<u8>,
    stream_pos: u64,
    reader: Option<Box<dyn Read + Send + Sync>>,
}

const PREFIX_CACHE_LIMIT: usize = 512 * 1024;

impl HttpMediaSource {
    fn open(url: &str) -> Result<Self, String> {
        let mut req = shared_agent()
            .get(url)
            .header("User-Agent", STREAM_UA)
            .header("Accept", "*/*");
        if url.contains("music.126.net") {
            req = req.header("Referer", "https://music.163.com/");
        } else if url.contains("qq.com") || url.contains("stream.qqmusic.qq.com") {
            req = req.header("Referer", "https://y.qq.com/");
        }
        let resp = req
            .call()
            .map_err(|e| format!("HTTP audio open failed: {e}"))?;
        let status = resp.status().as_u16();
        if status >= 400 {
            return Err(format!("HTTP audio status {status}"));
        }
        let byte_len = resp
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok());
        let accept_ranges = resp
            .headers()
            .get("accept-ranges")
            .and_then(|v| v.to_str().ok())
            .map(|s| !s.eq_ignore_ascii_case("none"))
            .unwrap_or(byte_len.is_some());
        let content_type = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.split(';').next().unwrap_or(s).trim().to_string());

        let reader: Box<dyn Read + Send + Sync> = Box::new(resp.into_body().into_reader());
        Ok(Self {
            url: url.to_string(),
            byte_len,
            accept_ranges,
            content_type,
            pos: 0,
            prefix_cache: Vec::with_capacity(64 * 1024),
            stream_pos: 0,
            reader: Some(reader),
        })
    }

    fn open_range(&mut self, offset: u64) -> io::Result<()> {
        let mut req = shared_agent()
            .get(&self.url)
            .header("User-Agent", STREAM_UA)
            .header("Accept", "*/*")
            .header("Range", &format!("bytes={offset}-"));
        if self.url.contains("music.126.net") {
            req = req.header("Referer", "https://music.163.com/");
        } else if self.url.contains("qq.com") || self.url.contains("stream.qqmusic.qq.com") {
            req = req.header("Referer", "https://y.qq.com/");
        }
        let resp = req
            .call()
            .map_err(|e| io::Error::new(io::ErrorKind::Other, format!("Range request failed: {e}")))?;
        let status = resp.status().as_u16();
        if status == 206 {
            self.reader = Some(Box::new(resp.into_body().into_reader()));
            self.stream_pos = offset;
            Ok(())
        } else if status == 200 && offset == 0 {
            self.reader = Some(Box::new(resp.into_body().into_reader()));
            self.stream_pos = 0;
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("Server did not honor Range seek (HTTP {status})"),
            ))
        }
    }
}

impl Read for HttpMediaSource {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if let Some(len) = self.byte_len {
            if self.pos >= len {
                return Ok(0);
            }
        }
        // Serve directly from prefix cache if available.
        let pos_usize = self.pos as usize;
        if pos_usize < self.prefix_cache.len() {
            let avail = self.prefix_cache.len() - pos_usize;
            let n = avail.min(buf.len());
            buf[..n].copy_from_slice(&self.prefix_cache[pos_usize..pos_usize + n]);
            self.pos += n as u64;
            return Ok(n);
        }

        // Re-align HTTP stream if seek moved us away from current stream cursor.
        if self.stream_pos != self.pos || self.reader.is_none() {
            if self.pos > self.stream_pos && (self.pos - self.stream_pos) <= 32 * 1024 && self.reader.is_some() {
                let mut skip = (self.pos - self.stream_pos) as usize;
                let mut tmp = [0u8; 4096];
                while skip > 0 {
                    let want = skip.min(tmp.len());
                    let r = self.reader.as_mut().unwrap().read(&mut tmp[..want])?;
                    if r == 0 {
                        return Ok(0);
                    }
                    if self.stream_pos as usize == self.prefix_cache.len()
                        && self.prefix_cache.len() < PREFIX_CACHE_LIMIT
                    {
                        let keep = (PREFIX_CACHE_LIMIT - self.prefix_cache.len()).min(r);
                        self.prefix_cache.extend_from_slice(&tmp[..keep]);
                    }
                    self.stream_pos += r as u64;
                    skip -= r;
                }
            } else {
                self.open_range(self.pos)?;
            }
        }

        let Some(reader) = self.reader.as_mut() else {
            return Ok(0);
        };
        let n = reader.read(buf)?;
        if n > 0 {
            if self.stream_pos as usize == self.prefix_cache.len()
                && self.prefix_cache.len() < PREFIX_CACHE_LIMIT
            {
                let keep = (PREFIX_CACHE_LIMIT - self.prefix_cache.len()).min(n);
                self.prefix_cache.extend_from_slice(&buf[..keep]);
            }
            self.stream_pos += n as u64;
            self.pos += n as u64;
        }
        Ok(n)
    }
}

impl Seek for HttpMediaSource {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let target: i64 = match pos {
            SeekFrom::Start(o) => o as i64,
            SeekFrom::Current(delta) => self.pos as i64 + delta,
            SeekFrom::End(delta) => {
                let len = self.byte_len.ok_or_else(|| {
                    io::Error::new(io::ErrorKind::Unsupported, "Unknown HTTP stream length")
                })?;
                len as i64 + delta
            }
        };
        if target < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Negative seek position",
            ));
        }
        let target_u64 = target as u64;
        if !self.accept_ranges && target_u64 as usize > self.prefix_cache.len() && target_u64 < self.stream_pos {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "HTTP server does not support Range requests",
            ));
        }
        self.pos = target_u64;
        Ok(self.pos)
    }
}

impl MediaSource for HttpMediaSource {
    fn is_seekable(&self) -> bool {
        self.accept_ranges && self.byte_len.is_some()
    }

    fn byte_len(&self) -> Option<u64> {
        self.byte_len
    }
}

/// Lightweight linear stereo resampler for adapting decoded sample rate to hardware output rate.
pub struct LinearResampler {
    in_rate: u32,
    out_rate: u32,
    step: f64,
    phase: f64,
    prev_l: f32,
    prev_r: f32,
    has_prev: bool,
}

impl LinearResampler {
    pub fn new(in_rate: u32, out_rate: u32) -> Self {
        let in_r = in_rate.max(1);
        let out_r = out_rate.max(1);
        Self {
            in_rate: in_r,
            out_rate: out_r,
            step: in_r as f64 / out_r as f64,
            phase: 0.0,
            prev_l: 0.0,
            prev_r: 0.0,
            has_prev: false,
        }
    }

    pub fn reconfigure(&mut self, in_rate: u32, out_rate: u32) {
        if self.in_rate != in_rate || self.out_rate != out_rate {
            *self = Self::new(in_rate, out_rate);
        }
    }

    pub fn reset(&mut self) {
        self.phase = 0.0;
        self.prev_l = 0.0;
        self.prev_r = 0.0;
        self.has_prev = false;
    }

    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if input.is_empty() {
            return;
        }
        if self.in_rate == self.out_rate {
            out.extend_from_slice(input);
            return;
        }
        let in_frames = input.len() / 2;
        if in_frames == 0 {
            return;
        }
        if !self.has_prev {
            self.prev_l = input[0];
            self.prev_r = input[1];
            self.has_prev = true;
        }

        let est = ((in_frames as f64 / self.step).ceil() as usize + 4) * 2;
        out.reserve(est);

        while self.phase < in_frames as f64 {
            let idx = self.phase.floor() as isize;
            let frac = (self.phase - idx as f64) as f32;
            let (l0, r0) = if idx <= 0 {
                (self.prev_l, self.prev_r)
            } else {
                let i = (idx as usize - 1) * 2;
                (input[i], input[i + 1])
            };
            let next_idx = (idx.max(0) as usize).min(in_frames - 1) * 2;
            let l1 = input[next_idx];
            let r1 = input[next_idx + 1];
            out.push(l0 + (l1 - l0) * frac);
            out.push(r0 + (r1 - r0) * frac);
            self.phase += self.step;
        }
        self.phase -= in_frames as f64;
        self.prev_l = input[(in_frames - 1) * 2];
        self.prev_r = input[(in_frames - 1) * 2 + 1];
    }
}
