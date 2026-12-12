use std::fs::File;
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use busic_core::http::stream_agent;
use symphonia::core::codecs::CodecParameters;
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::{MediaSource, MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::{Time, TimeBase};

const STREAM_UA: &str = "Mozilla/5.0 (Linux; Android 14; Busic) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/128.0.0.0 Mobile Safari/537.36";

/// Callback invoked when a cloud CDN URL expires (`401`/`403`/`404`/`410`) mid-stream or on open.
pub type UrlRefresher = Arc<dyn Fn() -> Result<String, String> + Send + Sync>;

pub enum AudioInput {
    FilePath(PathBuf),
    OpenFile {
        file: File,
        ext_hint: Option<String>,
    },
    HttpUrl {
        url: String,
        ext_hint: Option<String>,
        url_refresher: Option<UrlRefresher>,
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
        let mut has_hint = false;
        let mut shared_http: Option<SharedHttpSource> = None;

        let source: Box<dyn MediaSource> = match input {
            AudioInput::FilePath(path) => {
                if let Some(ext) = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .and_then(normalize_ext_hint)
                {
                    hint.with_extension(ext);
                    has_hint = true;
                }
                let file = File::open(&path)
                    .map_err(|e| format!("Failed to open audio file {}: {e}", path.display()))?;
                Box::new(file)
            }
            AudioInput::OpenFile { file, ext_hint } => {
                if let Some(ext) = ext_hint.as_deref().and_then(normalize_ext_hint) {
                    hint.with_extension(ext);
                    has_hint = true;
                }
                Box::new(file)
            }
            AudioInput::HttpUrl {
                url,
                ext_hint,
                url_refresher,
            } => {
                if let Some(ext) = ext_hint
                    .as_deref()
                    .and_then(normalize_ext_hint)
                    .or_else(|| guess_ext_from_url(&url))
                {
                    hint.with_extension(ext);
                    has_hint = true;
                }
                let http_src = HttpMediaSource::open(&url, url_refresher)?;
                if let Some(ct) = http_src
                    .content_type
                    .as_deref()
                    .filter(|ct| is_usable_audio_mime(ct))
                {
                    hint.mime_type(ct);
                    has_hint = true;
                }
                let shared = SharedHttpSource(Arc::new(Mutex::new(http_src)));
                shared_http = Some(shared.clone());
                Box::new(shared)
            }
            AudioInput::Memory { bytes, ext_hint } => {
                if let Some(ext) = ext_hint.as_deref().and_then(normalize_ext_hint) {
                    hint.with_extension(ext);
                    has_hint = true;
                }
                Box::new(Cursor::new(bytes))
            }
        };

        let mss = MediaSourceStream::new(source, MediaSourceStreamOptions::default());
        let format = match symphonia::default::get_probe().probe(
            &hint,
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        ) {
            Ok(fmt) => fmt,
            Err(first_err) => {
                // Cloud URLs sometimes report a mismatched extension/MIME (e.g. trial MP3 under
                // a FLAC request, or M4A under `.mp3`). Rewind via prefix_cache and retry sniffing
                // purely by container magic bytes with an empty Hint.
                if has_hint {
                    if let Some(mut shared) = shared_http {
                        if shared.seek(SeekFrom::Start(0)).is_ok() {
                            log::info!(
                                "Initial probe with hint failed ({first_err}); retrying magic-byte probe"
                            );
                            let retry_mss = MediaSourceStream::new(
                                Box::new(shared),
                                MediaSourceStreamOptions::default(),
                            );
                            symphonia::default::get_probe()
                                .probe(
                                    &Hint::new(),
                                    retry_mss,
                                    FormatOptions::default(),
                                    MetadataOptions::default(),
                                )
                                .map_err(|e| format!("Unsupported or invalid audio format: {e}"))?
                        } else {
                            return Err(format!(
                                "Unsupported or invalid audio format: {first_err}"
                            ));
                        }
                    } else {
                        return Err(format!("Unsupported or invalid audio format: {first_err}"));
                    }
                } else {
                    return Err(format!("Unsupported or invalid audio format: {first_err}"));
                }
            }
        };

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
        const MAX_CONSECUTIVE_DEMUX_ERRORS: u32 = 24;
        const MAX_CONSECUTIVE_DECODE_ERRORS: u32 = 32;
        let mut demux_errors = 0u32;
        let mut decode_errors = 0u32;

        loop {
            let packet = match self.format.next_packet() {
                Ok(Some(pkt)) => {
                    demux_errors = 0;
                    pkt
                }
                Ok(None) => return Ok(DecodeStep::Eof),
                Err(SymphoniaError::IoError(err)) if err.kind() == io::ErrorKind::UnexpectedEof => {
                    return Ok(DecodeStep::Eof);
                }
                Err(SymphoniaError::IoError(err)) if err.kind() == io::ErrorKind::Interrupted => {
                    continue;
                }
                Err(SymphoniaError::ResetRequired) => {
                    self.decoder.reset();
                    continue;
                }
                Err(SymphoniaError::DecodeError(msg)) => {
                    demux_errors += 1;
                    if demux_errors <= MAX_CONSECUTIVE_DEMUX_ERRORS {
                        log::debug!("Skipping corrupt demux frame ({demux_errors}): {msg}");
                        continue;
                    }
                    if self.info.duration_ms > 0
                        && self.last_position_ms + 3_000 >= self.info.duration_ms
                    {
                        log::debug!("Treating trailing demux errors near track end as EOF: {msg}");
                        return Ok(DecodeStep::Eof);
                    }
                    return Err(format!("Demux error: {msg}"));
                }
                Err(err) => return Err(format!("Demux error: {err}")),
            };

            if packet.track_id != self.track_id {
                continue;
            }

            let pts = packet.pts;
            let decoded = match self.decoder.decode(&packet) {
                Ok(buf) => {
                    decode_errors = 0;
                    buf
                }
                Err(SymphoniaError::DecodeError(msg)) => {
                    decode_errors += 1;
                    if decode_errors <= MAX_CONSECUTIVE_DECODE_ERRORS {
                        log::debug!("Skipping corrupt audio packet ({decode_errors}): {msg}");
                        continue;
                    }
                    return Err(format!("Decode error: {msg}"));
                }
                Err(SymphoniaError::IoError(err)) if err.kind() == io::ErrorKind::UnexpectedEof => {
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

fn normalize_ext_hint(raw: &str) -> Option<&'static str> {
    match raw
        .trim()
        .trim_start_matches('.')
        .to_ascii_lowercase()
        .as_str()
    {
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

fn is_usable_audio_mime(ct: &str) -> bool {
    let lower = ct.trim().to_ascii_lowercase();
    lower.starts_with("audio/")
        || lower == "video/mp4"
        || lower == "video/webm"
        || lower == "application/ogg"
}

fn is_non_audio_error_mime(ct: &str) -> bool {
    let lower = ct.trim().to_ascii_lowercase();
    lower.starts_with("text/html")
        || lower.starts_with("text/xml")
        || lower.starts_with("application/json")
        || lower.starts_with("application/xml")
}

pub fn guess_ext_from_url(url: &str) -> Option<&'static str> {
    let clean = url.split(['?', '#']).next().unwrap_or(url);
    let ext = Path::new(clean).extension().and_then(|e| e.to_str())?;
    normalize_ext_hint(ext)
}

#[derive(Clone)]
struct SharedHttpSource(Arc<Mutex<HttpMediaSource>>);

impl Read for SharedHttpSource {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0
            .lock()
            .map_err(|_| io::Error::other("HTTP audio source lock poisoned"))?
            .read(buf)
    }
}

impl Seek for SharedHttpSource {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.0
            .lock()
            .map_err(|_| io::Error::other("HTTP audio source lock poisoned"))?
            .seek(pos)
    }
}

impl MediaSource for SharedHttpSource {
    fn is_seekable(&self) -> bool {
        self.0.lock().map(|s| s.is_seekable()).unwrap_or(false)
    }

    fn byte_len(&self) -> Option<u64> {
        self.0.lock().ok().and_then(|s| s.byte_len())
    }
}

/// Resilient seekable HTTP/HTTPS `MediaSource` backed by a streaming agent (no global timeout),
/// three contiguous RAM caches (prefix + rolling stream window + tail for M4A `moov`/ID3v1),
/// automatic Range reconnection on mid-stream disconnects/timeouts, and CDN URL refresh on expiry.
struct HttpMediaSource {
    url: String,
    url_refresher: Option<UrlRefresher>,
    byte_len: Option<u64>,
    accept_ranges: bool,
    pub content_type: Option<String>,
    pos: u64,
    /// Contiguous bytes `[0 .. prefix_cache.len()]` so probing & rewind stay instant.
    prefix_cache: Vec<u8>,
    /// Contiguous rolling window `[window_start .. window_start + window_buf.len()]`.
    window_start: u64,
    window_buf: Vec<u8>,
    /// Contiguous tail slice `[tail_start .. tail_start + tail_bytes.len()]` for M4A `moov` / ID3v1.
    tail_cache: Option<(u64, Vec<u8>)>,
    stream_pos: u64,
    reader: Option<Box<dyn Read + Send + Sync>>,
}

const PREFIX_CACHE_LIMIT: usize = 512 * 1024;
const WINDOW_CACHE_LIMIT: usize = 512 * 1024;
const TAIL_CACHE_LIMIT: usize = 512 * 1024;
const FORWARD_SKIP_THRESHOLD: u64 = 64 * 1024;
const MAX_NON_RANGE_SKIP: u64 = 64 * 1024 * 1024;
const MAX_RECONNECT_ATTEMPTS: usize = 4;

enum RangeOpenOutcome {
    Ready,
    Eof,
}

fn parse_content_range(header: &str) -> (Option<u64>, Option<u64>) {
    let trimmed = header.trim();
    let rest = trimmed
        .strip_prefix("bytes ")
        .or_else(|| trimmed.strip_prefix("BYTES "))
        .unwrap_or(trimmed);
    let (range_part, total_part) = match rest.split_once('/') {
        Some((r, t)) => (r.trim(), Some(t.trim())),
        None => (rest.trim(), None),
    };
    let start = if range_part == "*" {
        None
    } else {
        range_part
            .split_once('-')
            .and_then(|(s, _)| s.trim().parse::<u64>().ok())
    };
    let total = total_part
        .filter(|&t| t != "*")
        .and_then(|t| t.parse::<u64>().ok());
    (start, total)
}

fn build_audio_get(
    url: &str,
    range_offset: Option<u64>,
) -> ureq::RequestBuilder<ureq::typestate::WithoutBody> {
    let mut req = stream_agent()
        .get(url)
        .header("User-Agent", STREAM_UA)
        .header("Accept", "*/*")
        .header("Accept-Encoding", "identity");
    if let Some(offset) = range_offset {
        req = req.header("Range", &format!("bytes={offset}-"));
    }
    if url.contains("music.126.net") {
        req = req.header("Referer", "https://music.163.com/");
    } else if url.contains("qq.com") || url.contains("stream.qqmusic.qq.com") {
        req = req.header("Referer", "https://y.qq.com/");
    }
    req
}

impl HttpMediaSource {
    fn open(url: &str, url_refresher: Option<UrlRefresher>) -> Result<Self, String> {
        let mut active_url = url.to_string();
        let mut refreshed = false;
        let mut connect_attempts = 0usize;

        let resp = loop {
            let resp = match build_audio_get(&active_url, None).call() {
                Ok(r) => r,
                Err(e) => {
                    connect_attempts += 1;
                    if connect_attempts < 2 {
                        log::warn!("Initial HTTP audio open failed ({e}); retrying");
                        std::thread::sleep(Duration::from_millis(200));
                        continue;
                    }
                    return Err(format!("HTTP audio open failed: {e}"));
                }
            };
            let status = resp.status().as_u16();
            if matches!(status, 401 | 403 | 404 | 410) && !refreshed {
                if let Some(ref refresher) = url_refresher {
                    refreshed = true;
                    if let Ok(fresh_url) = refresher() {
                        if !fresh_url.is_empty() {
                            log::info!(
                                "Initial HTTP audio open got {status}; retrying with refreshed URL"
                            );
                            active_url = fresh_url;
                            continue;
                        }
                    }
                }
            }
            if status >= 400 {
                return Err(format!("HTTP audio status {status}"));
            }
            break resp;
        };

        let byte_len = resp
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok());
        let accept_ranges = resp
            .headers()
            .get("accept-ranges")
            .and_then(|v| v.to_str().ok())
            .map(|s| !s.trim().eq_ignore_ascii_case("none"))
            .unwrap_or(byte_len.is_some());
        let content_type = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.split(';').next().unwrap_or(s).trim().to_string());

        if let Some(ct) = content_type.as_deref() {
            if is_non_audio_error_mime(ct) {
                return Err(format!("HTTP audio URL returned non-audio content ({ct})"));
            }
        }

        let reader: Box<dyn Read + Send + Sync> = Box::new(resp.into_body().into_reader());
        Ok(Self {
            url: active_url,
            url_refresher,
            byte_len,
            accept_ranges,
            content_type,
            pos: 0,
            prefix_cache: Vec::with_capacity(64 * 1024),
            window_start: 0,
            window_buf: Vec::new(),
            tail_cache: None,
            stream_pos: 0,
            reader: Some(reader),
        })
    }

    fn try_read_cached(&mut self, buf: &mut [u8]) -> Option<usize> {
        let pos = self.pos;

        // 1. Prefix cache [0 .. prefix_cache.len()]
        if pos < self.prefix_cache.len() as u64 {
            let idx = pos as usize;
            let n = (self.prefix_cache.len() - idx).min(buf.len());
            buf[..n].copy_from_slice(&self.prefix_cache[idx..idx + n]);
            self.pos += n as u64;
            return Some(n);
        }

        // 2. Rolling stream window [window_start .. window_start + window_buf.len()]
        let win_end = self.window_start + self.window_buf.len() as u64;
        if pos >= self.window_start && pos < win_end {
            let idx = (pos - self.window_start) as usize;
            let n = (self.window_buf.len() - idx).min(buf.len());
            buf[..n].copy_from_slice(&self.window_buf[idx..idx + n]);
            self.pos += n as u64;
            return Some(n);
        }

        // 3. Tail cache [tail_start .. tail_start + tail_bytes.len()]
        if let Some((tail_start, ref tail_bytes)) = self.tail_cache {
            let tail_end = tail_start + tail_bytes.len() as u64;
            if pos >= tail_start && pos < tail_end {
                let idx = (pos - tail_start) as usize;
                let n = (tail_bytes.len() - idx).min(buf.len());
                buf[..n].copy_from_slice(&tail_bytes[idx..idx + n]);
                self.pos += n as u64;
                return Some(n);
            }
        }

        None
    }

    fn record_stream_bytes(&mut self, offset: u64, data: &[u8]) {
        if data.is_empty() {
            return;
        }

        // 1. Extend contiguous prefix cache from 0
        if offset == self.prefix_cache.len() as u64 && self.prefix_cache.len() < PREFIX_CACHE_LIMIT
        {
            let keep = (PREFIX_CACHE_LIMIT - self.prefix_cache.len()).min(data.len());
            self.prefix_cache.extend_from_slice(&data[..keep]);
        }

        // 2. Maintain contiguous rolling stream window
        let win_end = self.window_start + self.window_buf.len() as u64;
        if self.window_buf.is_empty() || offset != win_end {
            self.window_buf.clear();
            if data.len() > WINDOW_CACHE_LIMIT {
                let drop_n = data.len() - WINDOW_CACHE_LIMIT;
                self.window_start = offset + drop_n as u64;
                self.window_buf.extend_from_slice(&data[drop_n..]);
            } else {
                self.window_start = offset;
                self.window_buf.extend_from_slice(data);
            }
        } else {
            self.window_buf.extend_from_slice(data);
            if self.window_buf.len() > WINDOW_CACHE_LIMIT {
                let excess = self.window_buf.len() - WINDOW_CACHE_LIMIT;
                self.window_buf.drain(..excess);
                self.window_start += excess as u64;
            }
        }

        // 3. Capture contiguous tail region (M4A moov / ID3v1 / APEv2)
        if let Some(total) = self.byte_len {
            let tail_floor = total.saturating_sub(TAIL_CACHE_LIMIT as u64);
            let end = offset + data.len() as u64;
            if end > tail_floor {
                let slice_start = if offset < tail_floor {
                    (tail_floor - offset) as usize
                } else {
                    0
                };
                let chunk_offset = offset + slice_start as u64;
                let chunk = &data[slice_start..];
                match &mut self.tail_cache {
                    Some((ts, tb)) if chunk_offset == *ts + tb.len() as u64 => {
                        let avail = TAIL_CACHE_LIMIT.saturating_sub(tb.len());
                        let keep = avail.min(chunk.len());
                        tb.extend_from_slice(&chunk[..keep]);
                    }
                    Some((ts, tb))
                        if chunk_offset >= *ts
                            && chunk_offset + chunk.len() as u64 <= *ts + tb.len() as u64 =>
                    {
                        // Already covered by tail cache
                    }
                    _ => {
                        let keep = TAIL_CACHE_LIMIT.min(chunk.len());
                        self.tail_cache = Some((chunk_offset, chunk[..keep].to_vec()));
                    }
                }
            }
        }
    }

    fn skip_reader_bytes(&mut self, mut to_skip: u64) -> io::Result<bool> {
        let mut tmp = [0u8; 8192];
        while to_skip > 0 {
            let want = (to_skip as usize).min(tmp.len());
            let Some(reader) = self.reader.as_mut() else {
                return Ok(false);
            };
            let r = match reader.read(&mut tmp[..want]) {
                Ok(r) => r,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            if r == 0 {
                return Ok(false);
            }
            let cur = self.stream_pos;
            self.record_stream_bytes(cur, &tmp[..r]);
            self.stream_pos += r as u64;
            to_skip -= r as u64;
        }
        Ok(true)
    }

    /// Fetches the tail slice `[offset..total]` into `tail_cache` via a dedicated one-shot Range
    /// request WITHOUT disturbing the live sequential `self.reader` (e.g. during Symphonia 0.6's
    /// upfront `probe_trailing()` or M4A `moov` inspection at the end of a file).
    fn fetch_tail_into_cache(&mut self, offset: u64) -> io::Result<bool> {
        let Some(total) = self.byte_len else {
            return Ok(false);
        };
        if offset >= total || (total - offset) > TAIL_CACHE_LIMIT as u64 {
            return Ok(false);
        }

        let mut refreshed = false;
        loop {
            let resp = build_audio_get(&self.url, Some(offset))
                .call()
                .map_err(|e| io::Error::other(format!("Tail range request failed: {e}")))?;
            let status = resp.status().as_u16();

            if matches!(status, 401 | 403 | 404 | 410) && !refreshed {
                if let Some(ref refresher) = self.url_refresher {
                    refreshed = true;
                    if let Ok(fresh_url) = refresher() {
                        if !fresh_url.is_empty() {
                            log::info!(
                                "HTTP tail Range at {offset} got {status}; refreshed CDN URL"
                            );
                            self.url = fresh_url;
                            continue;
                        }
                    }
                }
            }

            if status == 206 {
                let (range_start, parsed_total) = resp
                    .headers()
                    .get("content-range")
                    .and_then(|v| v.to_str().ok())
                    .map(parse_content_range)
                    .unwrap_or((Some(offset), Some(total)));
                if let Some(t) = parsed_total {
                    self.byte_len = Some(t);
                }
                let actual_start = range_start.unwrap_or(offset);
                if actual_start > offset {
                    return Ok(false);
                }
                let mut rdr = resp.into_body().into_reader();
                let mut skip = offset - actual_start;
                let mut scratch = [0u8; 4096];
                while skip > 0 {
                    let want = (skip as usize).min(scratch.len());
                    let r = rdr.read(&mut scratch[..want])?;
                    if r == 0 {
                        break;
                    }
                    skip -= r as u64;
                }
                let max_bytes = (total - offset).min(TAIL_CACHE_LIMIT as u64) as usize;
                let mut tail_buf = Vec::with_capacity(max_bytes);
                let mut chunk = [0u8; 8192];
                while tail_buf.len() < max_bytes {
                    let want = (max_bytes - tail_buf.len()).min(chunk.len());
                    match rdr.read(&mut chunk[..want]) {
                        Ok(0) => break,
                        Ok(n) => tail_buf.extend_from_slice(&chunk[..n]),
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Err(e) => return Err(e),
                    }
                }
                if !tail_buf.is_empty() {
                    self.tail_cache = Some((offset, tail_buf));
                    return Ok(true);
                }
                return Ok(false);
            } else if status == 200 {
                // Server does not honor Range; let normal fallback handle it.
                self.accept_ranges = false;
                return Ok(false);
            } else if status == 416 {
                if let Some((_, Some(t))) = resp
                    .headers()
                    .get("content-range")
                    .and_then(|v| v.to_str().ok())
                    .map(parse_content_range)
                {
                    self.byte_len = Some(t);
                }
                return Ok(false);
            } else {
                return Err(io::Error::other(format!(
                    "HTTP tail Range returned status {status}"
                )));
            }
        }
    }

    fn open_range(&mut self, offset: u64) -> io::Result<RangeOpenOutcome> {
        let mut refreshed = false;

        loop {
            let resp = build_audio_get(&self.url, Some(offset))
                .call()
                .map_err(|e| io::Error::other(format!("Range request failed: {e}")))?;
            let status = resp.status().as_u16();

            if matches!(status, 401 | 403 | 404 | 410) && !refreshed {
                if let Some(ref refresher) = self.url_refresher {
                    refreshed = true;
                    if let Ok(fresh_url) = refresher() {
                        if !fresh_url.is_empty() {
                            log::info!(
                                "HTTP audio Range at {offset} got {status}; refreshed CDN URL"
                            );
                            self.url = fresh_url;
                            continue;
                        }
                    }
                }
            }

            if status == 206 {
                let (range_start, total_len) = resp
                    .headers()
                    .get("content-range")
                    .and_then(|v| v.to_str().ok())
                    .map(parse_content_range)
                    .unwrap_or((Some(offset), None));
                if let Some(total) = total_len {
                    self.byte_len = Some(total);
                }
                let actual_start = range_start.unwrap_or(offset);
                if actual_start > offset {
                    return Err(io::Error::other(format!(
                        "Server returned unexpected Content-Range start {actual_start} > {offset}"
                    )));
                }
                self.reader = Some(Box::new(resp.into_body().into_reader()));
                self.stream_pos = actual_start;
                if actual_start < offset {
                    if !self.skip_reader_bytes(offset - actual_start)? {
                        self.reader = None;
                        return Ok(RangeOpenOutcome::Eof);
                    }
                }
                return Ok(RangeOpenOutcome::Ready);
            } else if status == 200 {
                if let Some(cl) = resp
                    .headers()
                    .get("content-length")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.trim().parse::<u64>().ok())
                {
                    self.byte_len = Some(cl);
                }
                self.reader = Some(Box::new(resp.into_body().into_reader()));
                self.stream_pos = 0;
                if offset == 0 {
                    return Ok(RangeOpenOutcome::Ready);
                }
                // Server ignored Range header and sent the full stream from 0.
                self.accept_ranges = false;
                if offset <= MAX_NON_RANGE_SKIP {
                    log::info!(
                        "HTTP audio server returned 200 instead of 206 for offset {offset}; draining forward"
                    );
                    if !self.skip_reader_bytes(offset)? {
                        self.reader = None;
                        return Ok(RangeOpenOutcome::Eof);
                    }
                    return Ok(RangeOpenOutcome::Ready);
                }
                self.reader = None;
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    format!("Server did not honor Range seek to {offset} (HTTP 200)"),
                ));
            } else if status == 416 {
                if let Some((_, Some(total))) = resp
                    .headers()
                    .get("content-range")
                    .and_then(|v| v.to_str().ok())
                    .map(parse_content_range)
                {
                    self.byte_len = Some(total);
                }
                self.reader = None;
                if self.byte_len.is_some_and(|len| offset >= len) {
                    return Ok(RangeOpenOutcome::Eof);
                }
                return Err(io::Error::other("HTTP 416 Range Not Satisfiable"));
            } else {
                self.reader = None;
                return Err(io::Error::other(format!(
                    "HTTP Range request returned status {status}"
                )));
            }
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
        if let Some(n) = self.try_read_cached(buf) {
            return Ok(n);
        }

        // Fast-path for tail metadata probes (Symphonia 0.6 `probe_trailing()`, ID3v1, APEv2, M4A
        // `moov`): fetch the tail into `tail_cache` without closing the active stream near offset 0!
        if self.reader.is_some()
            && self.accept_ranges
            && self.pos > self.stream_pos.saturating_add(FORWARD_SKIP_THRESHOLD)
            && self.byte_len.is_some_and(|total| {
                self.pos < total && (total - self.pos) <= TAIL_CACHE_LIMIT as u64
            })
        {
            if let Ok(true) = self.fetch_tail_into_cache(self.pos) {
                if let Some(n) = self.try_read_cached(buf) {
                    return Ok(n);
                }
            }
        }

        let mut last_err: Option<io::Error> = None;

        for attempt in 0..MAX_RECONNECT_ATTEMPTS {
            if attempt > 0 {
                let delay_ms = match attempt {
                    1 => 180,
                    2 => 500,
                    _ => 1000,
                };
                std::thread::sleep(Duration::from_millis(delay_ms));
            }

            // Ensure underlying HTTP reader is aligned at `self.pos`.
            if self.stream_pos != self.pos || self.reader.is_none() {
                let delta = self.pos.saturating_sub(self.stream_pos);
                let can_skip = self.reader.is_some()
                    && self.pos > self.stream_pos
                    && (delta <= FORWARD_SKIP_THRESHOLD
                        || (!self.accept_ranges && delta <= MAX_NON_RANGE_SKIP));
                if can_skip {
                    match self.skip_reader_bytes(self.pos - self.stream_pos) {
                        Ok(true) => {}
                        Ok(false) => {
                            if self.byte_len.is_some_and(|len| self.pos < len) {
                                self.reader = None;
                                match self.open_range(self.pos) {
                                    Ok(RangeOpenOutcome::Ready) => {}
                                    Ok(RangeOpenOutcome::Eof) => return Ok(0),
                                    Err(e) => {
                                        log::warn!(
                                            "HTTP reconnect after short skip failed (attempt {}/{}): {e}",
                                            attempt + 1,
                                            MAX_RECONNECT_ATTEMPTS
                                        );
                                        last_err = Some(e);
                                        continue;
                                    }
                                }
                            } else {
                                return Ok(0);
                            }
                        }
                        Err(e) => {
                            log::warn!(
                                "HTTP skip error at byte {} (attempt {}/{}): {e}",
                                self.stream_pos,
                                attempt + 1,
                                MAX_RECONNECT_ATTEMPTS
                            );
                            self.reader = None;
                            last_err = Some(e);
                            continue;
                        }
                    }
                } else {
                    match self.open_range(self.pos) {
                        Ok(RangeOpenOutcome::Ready) => {}
                        Ok(RangeOpenOutcome::Eof) => return Ok(0),
                        Err(e) => {
                            log::warn!(
                                "HTTP Range reconnect at byte {} failed (attempt {}/{}): {e}",
                                self.pos,
                                attempt + 1,
                                MAX_RECONNECT_ATTEMPTS
                            );
                            self.reader = None;
                            last_err = Some(e);
                            continue;
                        }
                    }
                }
            }

            let read_res = loop {
                let Some(reader) = self.reader.as_mut() else {
                    break Ok(0);
                };
                match reader.read(buf) {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    other => break other,
                }
            };

            match read_res {
                Ok(n) if n > 0 => {
                    let cur = self.pos;
                    self.record_stream_bytes(cur, &buf[..n]);
                    self.stream_pos += n as u64;
                    self.pos += n as u64;
                    return Ok(n);
                }
                Ok(_) => {
                    // Check for premature TCP close before reaching Content-Length.
                    if let Some(len) = self.byte_len {
                        if self.pos < len {
                            log::warn!(
                                "HTTP audio stream ended early at {}/{} bytes (attempt {}/{}), reconnecting",
                                self.pos,
                                len,
                                attempt + 1,
                                MAX_RECONNECT_ATTEMPTS
                            );
                            self.reader = None;
                            last_err = Some(io::Error::new(
                                io::ErrorKind::UnexpectedEof,
                                format!("HTTP audio truncated at {}/{len}", self.pos),
                            ));
                            continue;
                        }
                    }
                    return Ok(0);
                }
                Err(e) => {
                    log::warn!(
                        "HTTP audio read error at byte {} (attempt {}/{}): {e}",
                        self.pos,
                        attempt + 1,
                        MAX_RECONNECT_ATTEMPTS
                    );
                    self.reader = None;
                    last_err = Some(e);
                    continue;
                }
            }
        }

        Err(last_err.unwrap_or_else(|| io::Error::other("HTTP audio stream failed after retries")))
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
        let in_prefix = target_u64 < self.prefix_cache.len() as u64;
        let in_window = target_u64 >= self.window_start
            && target_u64 < self.window_start + self.window_buf.len() as u64;
        let in_tail = self
            .tail_cache
            .as_ref()
            .is_some_and(|(ts, tb)| target_u64 >= *ts && target_u64 < *ts + tb.len() as u64);
        if !self.accept_ranges
            && !in_prefix
            && !in_window
            && !in_tail
            && target_u64 < self.stream_pos
            && target_u64 > MAX_NON_RANGE_SKIP
        {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Synthesizes a valid 16-bit stereo 44.1 kHz PCM WAV buffer of `num_frames` frames.
    fn make_test_wav(num_frames: usize) -> Vec<u8> {
        let channels: u16 = 2;
        let sample_rate: u32 = 44_100;
        let bits_per_sample: u16 = 16;
        let byte_rate = sample_rate * channels as u32 * (bits_per_sample as u32 / 8);
        let block_align = channels * (bits_per_sample / 8);
        let data_size = (num_frames * channels as usize * 2) as u32;
        let riff_size = 36 + data_size;

        let mut wav = Vec::with_capacity(44 + data_size as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&riff_size.to_le_bytes());
        wav.extend_from_slice(b"WAVE");
        wav.extend_from_slice(b"fmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
        wav.extend_from_slice(&channels.to_le_bytes());
        wav.extend_from_slice(&sample_rate.to_le_bytes());
        wav.extend_from_slice(&byte_rate.to_le_bytes());
        wav.extend_from_slice(&block_align.to_le_bytes());
        wav.extend_from_slice(&bits_per_sample.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_size.to_le_bytes());
        for i in 0..num_frames {
            let v = ((i as f32 * 0.05).sin() * 12_000.0) as i16;
            wav.extend_from_slice(&v.to_le_bytes());
            wav.extend_from_slice(&(-v).to_le_bytes());
        }
        wav
    }

    fn read_http_request(stream: &mut std::net::TcpStream) -> (String, Option<u64>) {
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut req_line = String::new();
        let _ = reader.read_line(&mut req_line);
        let path = req_line
            .split_whitespace()
            .nth(1)
            .unwrap_or("/")
            .to_string();
        let mut range_start = None;
        loop {
            let mut line = String::new();
            let n = reader.read_line(&mut line).unwrap_or(0);
            if n == 0 || line == "\r\n" || line == "\n" {
                break;
            }
            if let Some(val) = line
                .strip_prefix("Range:")
                .or_else(|| line.strip_prefix("range:"))
            {
                if let Some(rest) = val.trim().strip_prefix("bytes=") {
                    if let Some((s, _)) = rest.split_once('-') {
                        range_start = s.trim().parse::<u64>().ok();
                    }
                }
            }
        }
        (path, range_start)
    }

    #[test]
    fn parse_content_range_handles_standard_and_unsatisfiable_headers() {
        assert_eq!(
            parse_content_range("bytes 100-499/1000"),
            (Some(100), Some(1000))
        );
        assert_eq!(parse_content_range("bytes 0-10/*"), (Some(0), None));
        assert_eq!(parse_content_range("bytes */4096"), (None, Some(4096)));
    }

    #[test]
    fn http_stream_recovers_from_mid_stream_drop_and_mismatched_hint() {
        let wav = Arc::new(make_test_wav(65_536)); // ~262 KB
        let total = wav.len();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let req_count = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));

        let srv_wav = Arc::clone(&wav);
        let srv_reqs = Arc::clone(&req_count);
        let srv_stop = Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            while !srv_stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let n = srv_reqs.fetch_add(1, Ordering::SeqCst);
                        let (_path, range_start) = read_http_request(&mut stream);
                        let start = range_start.unwrap_or(0) as usize;
                        let total = srv_wav.len();
                        if n == 0 && range_start.is_none() {
                            // Initial response claims full Content-Length, then abruptly drops after 80 KB!
                            let hdr = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {total}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n"
                            );
                            let _ = stream.write_all(hdr.as_bytes());
                            let cut = (80 * 1024).min(total);
                            let _ = stream.write_all(&srv_wav[..cut]);
                            let _ = stream.flush();
                        } else {
                            let body = &srv_wav[start.min(total)..];
                            let end = total.saturating_sub(1);
                            let hdr = format!(
                                "HTTP/1.1 206 Partial Content\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{end}/{total}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                                body.len()
                            );
                            let _ = stream.write_all(hdr.as_bytes());
                            let _ = stream.write_all(body);
                            let _ = stream.flush();
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let url = format!("http://{addr}/cloud_track.flac");
        // Intentionally pass a wrong extension hint ("flac") to verify magic-byte probe fallback too!
        let mut dec = BusicDecoder::open(AudioInput::HttpUrl {
            url,
            ext_hint: Some("flac".to_string()),
            url_refresher: None,
        })
        .expect("decoder should probe WAV despite wrong flac hint");

        let mut total_samples = 0usize;
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match dec
                .decode_next_stereo(&mut buf)
                .expect("mid-stream disconnect must reconnect without demux error")
            {
                DecodeStep::Frames { .. } => total_samples += buf.len(),
                DecodeStep::Eof => break,
            }
        }
        stop.store(true, Ordering::SeqCst);
        let _ = handle.join();

        assert_eq!(total_samples, 65_536 * 2);
        assert!(
            req_count.load(Ordering::SeqCst) >= 2,
            "expected transparent Range reconnect after premature drop"
        );
        assert!(total > 80 * 1024);
    }

    #[test]
    fn http_stream_refreshes_expired_url_on_403_reconnect() {
        let wav = Arc::new(make_test_wav(50_000)); // ~200 KB
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let refreshed_hits = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let initial_served = Arc::new(std::sync::atomic::AtomicBool::new(false));

        let srv_wav = Arc::clone(&wav);
        let srv_refreshed = Arc::clone(&refreshed_hits);
        let srv_stop = Arc::clone(&stop);
        let srv_init = Arc::clone(&initial_served);
        let handle = std::thread::spawn(move || {
            while !srv_stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let (path, range_start) = read_http_request(&mut stream);
                        let total = srv_wav.len();
                        if path == "/expired.wav"
                            && range_start.is_none()
                            && !srv_init.swap(true, Ordering::SeqCst)
                        {
                            // First connection on `/expired.wav` drops early after 64 KB
                            let hdr = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {total}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n"
                            );
                            let _ = stream.write_all(hdr.as_bytes());
                            let _ = stream.write_all(&srv_wav[..64 * 1024]);
                            let _ = stream.flush();
                        } else if path == "/expired.wav" {
                            // Subsequent Range requests on old URL return 403 Forbidden (expired signature)
                            let hdr = "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                            let _ = stream.write_all(hdr.as_bytes());
                            let _ = stream.flush();
                        } else {
                            // Refreshed URL `/fresh.wav` serves requested byte range cleanly
                            srv_refreshed.fetch_add(1, Ordering::SeqCst);
                            let start = range_start.unwrap_or(0) as usize;
                            let body = &srv_wav[start.min(total)..];
                            let end = total.saturating_sub(1);
                            let hdr = format!(
                                "HTTP/1.1 206 Partial Content\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{end}/{total}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                                body.len()
                            );
                            let _ = stream.write_all(hdr.as_bytes());
                            let _ = stream.write_all(body);
                            let _ = stream.flush();
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let expired_url = format!("http://{addr}/expired.wav");
        let fresh_url = format!("http://{addr}/fresh.wav");
        let refresher: UrlRefresher = Arc::new(move || Ok(fresh_url.clone()));

        let mut dec = BusicDecoder::open(AudioInput::HttpUrl {
            url: expired_url,
            ext_hint: Some("wav".to_string()),
            url_refresher: Some(refresher),
        })
        .expect("initial open should succeed");

        let mut total_samples = 0usize;
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match dec
                .decode_next_stereo(&mut buf)
                .expect("403 reconnect should refresh URL and finish cleanly")
            {
                DecodeStep::Frames { .. } => total_samples += buf.len(),
                DecodeStep::Eof => break,
            }
        }
        stop.store(true, Ordering::SeqCst);
        let _ = handle.join();

        assert_eq!(total_samples, 50_000 * 2);
        assert!(refreshed_hits.load(Ordering::SeqCst) >= 1);
    }

    #[test]
    fn http_source_tail_cache_avoids_redundant_requests_and_handles_200_fallback() {
        let payload: Vec<u8> = (0..(128 * 1024)).map(|i| (i % 251) as u8).collect();
        let data = Arc::new(payload);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let req_count = Arc::new(AtomicUsize::new(0));

        let srv_data = Arc::clone(&data);
        let srv_reqs = Arc::clone(&req_count);
        let handle = std::thread::spawn(move || {
            for _ in 0..2 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let n = srv_reqs.fetch_add(1, Ordering::SeqCst);
                let (_path, _range) = read_http_request(&mut stream);
                // Server intentionally ignores Range and returns 200 OK with full payload!
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    srv_data.len()
                );
                let _ = stream.write_all(hdr.as_bytes());
                let _ = stream.write_all(&srv_data);
                let _ = stream.flush();
                if n == 1 {
                    break;
                }
            }
        });

        let mut src = HttpMediaSource::open(&format!("http://{addr}/no_range.bin"), None).unwrap();
        let mut head = [0u8; 64];
        src.read_exact(&mut head).unwrap();
        assert_eq!(&head, &data[..64]);

        // Seek to last 128 bytes (> FORWARD_SKIP_THRESHOLD so it triggers open_range -> 200 fallback)
        src.seek(SeekFrom::End(-128)).unwrap();
        let mut tail1 = [0u8; 128];
        src.read_exact(&mut tail1).unwrap();
        assert_eq!(&tail1, &data[data.len() - 128..]);

        // Re-seeking inside the tail must hit tail_cache with ZERO extra HTTP requests!
        let before = req_count.load(Ordering::SeqCst);
        src.seek(SeekFrom::End(-64)).unwrap();
        let mut tail2 = [0u8; 64];
        src.read_exact(&mut tail2).unwrap();
        assert_eq!(&tail2, &data[data.len() - 64..]);
        assert_eq!(req_count.load(Ordering::SeqCst), before);

        let _ = handle.join();
    }
}
