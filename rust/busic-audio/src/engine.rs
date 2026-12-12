use std::fs::File;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use busic_core::model::{AudioTrack, NeteaseQuality, PlayMode, QqMusicSession, TrackSource};
use busic_core::online::netease::NeteaseClient;
use busic_core::online::qqmusic;
use rand::RngExt;

use crate::breeze::{BreezeStemProcessor, ModelBytesLoader};
use crate::decoder::{AudioInput, BusicDecoder, DecodeStep, LinearResampler, UrlRefresher};
use crate::output::AudioOutput;
use crate::transition::{StreamingWsola, TrackAnalysis, analyze_bpm, mix_equal_power, next_beat_frame};

/// Platform hook for opening Android `content://` URIs as seekable files.
pub type ContentOpener = Arc<dyn Fn(&str) -> Result<File, String> + Send + Sync>;

/// Optional callback invoked when the engine emits a discrete state/track/error event,
/// used by GUI frontends to immediately wake their render loop while idle/paused.
pub type EventWaker = Arc<dyn Fn() + Send + Sync>;

#[derive(Debug, Clone, Default)]
pub struct PlaybackSnapshot {
    pub queue: Vec<AudioTrack>,
    pub current_index: Option<usize>,
    pub current_track: Option<AudioTrack>,
    pub is_playing: bool,
    pub is_buffering: bool,
    pub play_mode: PlayMode,
    pub position_ms: i64,
    pub duration_ms: i64,
    pub format_badge: String,
    pub error_message: Option<String>,
}

#[derive(Debug, Clone)]
pub enum EngineEvent {
    TrackChanged {
        track: AudioTrack,
        auto_transition: bool,
    },
    TransitionStarted,
    PlaybackStateChanged {
        is_playing: bool,
        is_buffering: bool,
    },
    Error(String),
}

enum EngineCommand {
    PlayTrack {
        track: AudioTrack,
        queue: Vec<AudioTrack>,
        start_pos_ms: i64,
        auto_play: bool,
    },
    RestoreQueue {
        queue: Vec<AudioTrack>,
        index: usize,
        position_ms: i64,
    },
    SetQueue {
        queue: Vec<AudioTrack>,
        current_index: Option<usize>,
    },
    Play,
    Pause,
    TogglePlayPause,
    SkipNext,
    SkipPrevious,
    SeekTo(i64),
    SetPlayMode(PlayMode),
    SetSeamlessTransition(bool),
    SetPreferredQuality(NeteaseQuality),
    SetQqSession(Option<QqMusicSession>),
    PlayNextInQueue(AudioTrack),
    JumpToQueueIndex(usize),
    RemoveFromQueue(usize),
    Stop,
}

pub struct BusicAudioEngine {
    tx: Sender<EngineCommand>,
    snapshot: Arc<RwLock<PlaybackSnapshot>>,
    live_position_ms: Arc<AtomicI64>,
    snapshot_version: Arc<AtomicU64>,
    events: Arc<std::sync::Mutex<Receiver<EngineEvent>>>,
    event_waker: Arc<RwLock<Option<EventWaker>>>,
}

impl BusicAudioEngine {
    pub fn start(
        content_opener: Option<ContentOpener>,
        breeze_loader: Option<ModelBytesLoader>,
        initial_quality: NeteaseQuality,
    ) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (evt_tx, evt_rx) = mpsc::channel();
        let snapshot = Arc::new(RwLock::new(PlaybackSnapshot::default()));
        let worker_snap = Arc::clone(&snapshot);
        let live_position_ms = Arc::new(AtomicI64::new(0));
        let worker_pos = Arc::clone(&live_position_ms);
        let snapshot_version = Arc::new(AtomicU64::new(0));
        let worker_ver = Arc::clone(&snapshot_version);
        let event_waker: Arc<RwLock<Option<EventWaker>>> = Arc::new(RwLock::new(None));
        let worker_waker = Arc::clone(&event_waker);

        std::thread::Builder::new()
            .name("busic-audio-engine".to_string())
            .spawn(move || {
                let mut worker = AudioWorker::new(
                    cmd_rx,
                    evt_tx,
                    worker_snap,
                    worker_pos,
                    worker_ver,
                    worker_waker,
                    content_opener,
                    breeze_loader,
                    initial_quality,
                );
                worker.run();
            })
            .expect("Failed to spawn busic-audio-engine thread");

        Self {
            tx: cmd_tx,
            snapshot,
            live_position_ms,
            snapshot_version,
            events: Arc::new(std::sync::Mutex::new(evt_rx)),
            event_waker,
        }
    }

    pub fn set_event_waker(&self, waker: EventWaker) {
        if let Ok(mut guard) = self.event_waker.write() {
            *guard = Some(waker);
        }
    }

    #[inline]
    pub fn live_position_ms(&self) -> i64 {
        self.live_position_ms.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn snapshot_version(&self) -> u64 {
        self.snapshot_version.load(Ordering::Acquire)
    }

    pub fn snapshot(&self) -> PlaybackSnapshot {
        let mut snap = self.snapshot.read().map(|s| s.clone()).unwrap_or_default();
        snap.position_ms = self.live_position_ms();
        snap
    }

    pub fn drain_events(&self) -> Vec<EngineEvent> {
        let mut out = Vec::new();
        if let Ok(rx) = self.events.lock() {
            while let Ok(evt) = rx.try_recv() {
                out.push(evt);
            }
        }
        out
    }

    pub fn play_track(&self, track: AudioTrack, queue: Vec<AudioTrack>) {
        let _ = self.tx.send(EngineCommand::PlayTrack {
            track,
            queue,
            start_pos_ms: 0,
            auto_play: true,
        });
    }

    pub fn restore_queue(&self, queue: Vec<AudioTrack>, index: usize, position_ms: i64) {
        let _ = self.tx.send(EngineCommand::RestoreQueue {
            queue,
            index,
            position_ms,
        });
    }

    pub fn set_queue(&self, queue: Vec<AudioTrack>, current_index: Option<usize>) {
        let _ = self.tx.send(EngineCommand::SetQueue {
            queue,
            current_index,
        });
    }

    pub fn play(&self) {
        let _ = self.tx.send(EngineCommand::Play);
    }

    pub fn pause(&self) {
        let _ = self.tx.send(EngineCommand::Pause);
    }

    pub fn toggle_play_pause(&self) {
        let _ = self.tx.send(EngineCommand::TogglePlayPause);
    }

    pub fn skip_next(&self) {
        let _ = self.tx.send(EngineCommand::SkipNext);
    }

    pub fn skip_previous(&self) {
        let _ = self.tx.send(EngineCommand::SkipPrevious);
    }

    pub fn seek_to(&self, position_ms: i64) {
        let _ = self.tx.send(EngineCommand::SeekTo(position_ms));
    }

    pub fn set_play_mode(&self, mode: PlayMode) {
        let _ = self.tx.send(EngineCommand::SetPlayMode(mode));
    }

    pub fn set_seamless_transition(&self, enabled: bool) {
        let _ = self.tx.send(EngineCommand::SetSeamlessTransition(enabled));
    }

    pub fn set_preferred_quality(&self, quality: NeteaseQuality) {
        let _ = self.tx.send(EngineCommand::SetPreferredQuality(quality));
    }

    pub fn set_qq_session(&self, session: Option<QqMusicSession>) {
        let _ = self.tx.send(EngineCommand::SetQqSession(session));
    }

    pub fn play_next_in_queue(&self, track: AudioTrack) {
        let _ = self.tx.send(EngineCommand::PlayNextInQueue(track));
    }

    pub fn jump_to_queue_index(&self, index: usize) {
        let _ = self.tx.send(EngineCommand::JumpToQueueIndex(index));
    }

    pub fn remove_from_queue(&self, index: usize) {
        let _ = self.tx.send(EngineCommand::RemoveFromQueue(index));
    }

    pub fn stop(&self) {
        let _ = self.tx.send(EngineCommand::Stop);
    }
}

struct AudioWorker {
    rx: Receiver<EngineCommand>,
    evt_tx: Sender<EngineEvent>,
    snapshot: Arc<RwLock<PlaybackSnapshot>>,
    live_position_ms: Arc<AtomicI64>,
    snapshot_version: Arc<AtomicU64>,
    event_waker: Arc<RwLock<Option<EventWaker>>>,
    content_opener: Option<ContentOpener>,
    preferred_quality: NeteaseQuality,
    qq_session: Option<QqMusicSession>,
    output: Option<AudioOutput>,
    output_rate: u32,
    decoder: Option<BusicDecoder>,
    /// Decoder opened ahead of time so the next track can be promoted without
    /// tearing down the output stream or clearing the ring buffer.
    next_decoder: Option<BusicDecoder>,
    next_index: Option<usize>,
    stem_processor: BreezeStemProcessor,
    resampler: LinearResampler,
    next_resampler: LinearResampler,
    next_stretcher: StreamingWsola,
    current_analysis: TrackAnalysis,
    next_analysis: TrackAnalysis,
    current_analysis_samples: Vec<f32>,
    transition_active: bool,
    transition_frames_done: usize,
    transition_frames_total: usize,
    next_prefetched: Vec<f32>,
    next_prefetch_offset: usize,
    next_decoded_buf: Vec<f32>,
    next_resampled_buf: Vec<f32>,
    transition_next_buf: Vec<f32>,

    queue: Vec<AudioTrack>,
    current_index: Option<usize>,
    play_mode: PlayMode,
    seamless_transition: bool,
    is_playing: bool,
    is_buffering: bool,
    eof_reached: bool,
    position_base_ms: i64,
    duration_ms: i64,
    format_badge: String,
    error_message: Option<String>,
    pending_restore_pos_ms: Option<i64>,

    decoded_buf: Vec<f32>,
    stem_buf: Vec<f32>,
    resampled_buf: Vec<f32>,
    pending_out: Vec<f32>,
    pending_offset: usize,
}

impl AudioWorker {
    fn new(
        rx: Receiver<EngineCommand>,
        evt_tx: Sender<EngineEvent>,
        snapshot: Arc<RwLock<PlaybackSnapshot>>,
        live_position_ms: Arc<AtomicI64>,
        snapshot_version: Arc<AtomicU64>,
        event_waker: Arc<RwLock<Option<EventWaker>>>,
        content_opener: Option<ContentOpener>,
        breeze_loader: Option<ModelBytesLoader>,
        initial_quality: NeteaseQuality,
    ) -> Self {
        Self {
            rx,
            evt_tx,
            snapshot,
            live_position_ms,
            snapshot_version,
            event_waker,
            content_opener,
            preferred_quality: initial_quality,
            qq_session: None,
            output: None,
            output_rate: 48_000,
            decoder: None,
            next_decoder: None,
            next_index: None,
            stem_processor: BreezeStemProcessor::new(breeze_loader),
            resampler: LinearResampler::new(44_100, 48_000),
            next_resampler: LinearResampler::new(44_100, 48_000),
            next_stretcher: StreamingWsola::new(48_000),
            current_analysis: TrackAnalysis::default(),
            next_analysis: TrackAnalysis::default(),
            current_analysis_samples: Vec::with_capacity(48_000 * 2 * 8),
            transition_active: false,
            transition_frames_done: 0,
            transition_frames_total: 0,
            next_prefetched: Vec::new(),
            next_prefetch_offset: 0,
            next_decoded_buf: Vec::with_capacity(8192),
            next_resampled_buf: Vec::with_capacity(8192),
            transition_next_buf: Vec::with_capacity(8192),
            queue: Vec::new(),
            current_index: None,
            play_mode: PlayMode::Order,
            seamless_transition: true,
            is_playing: false,
            is_buffering: false,
            eof_reached: false,
            position_base_ms: 0,
            duration_ms: 0,
            format_badge: String::new(),
            error_message: None,
            pending_restore_pos_ms: None,
            decoded_buf: Vec::with_capacity(8192),
            stem_buf: Vec::with_capacity(16384),
            resampled_buf: Vec::with_capacity(16384),
            pending_out: Vec::new(),
            pending_offset: 0,
        }
    }

    fn run(&mut self) {
        loop {
            // Drain all pending commands first so UI interactions stay super responsive.
            let mut got_cmd = false;
            while let Ok(cmd) = self.rx.try_recv() {
                got_cmd = true;
                self.handle_command(cmd);
            }

            if self.is_playing && self.decoder.is_some() {
                self.pump_audio();
                self.live_position_ms
                    .store(self.current_position_ms(), Ordering::Relaxed);
                if !got_cmd {
                    std::thread::sleep(Duration::from_millis(6));
                }
            } else {
                // Sleep cleanly waiting for the next command.
                match self.rx.recv_timeout(Duration::from_millis(80)) {
                    Ok(cmd) => self.handle_command(cmd),
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        }
    }

    fn ensure_output(&mut self, preferred_rate: u32) -> Result<(), String> {
        if self.output.is_none() {
            let out = AudioOutput::open(preferred_rate)?;
            self.output_rate = out.sample_rate();
            self.output = Some(out);
        }
        Ok(())
    }

    fn current_position_ms(&self) -> i64 {
        let played_frames = self
            .output
            .as_ref()
            .map(|o| o.ring().frames_consumed())
            .unwrap_or(0);
        let elapsed_ms = (played_frames as i64 * 1000) / self.output_rate.max(1) as i64;
        let pos = self.position_base_ms + elapsed_ms;
        if self.duration_ms > 0 {
            pos.min(self.duration_ms)
        } else {
            pos.max(0)
        }
    }

    fn publish_snapshot(&mut self) {
        let current_track = self
            .current_index
            .and_then(|idx| self.queue.get(idx))
            .cloned();
        let pos = self.current_position_ms();
        self.live_position_ms.store(pos, Ordering::Relaxed);
        if let Ok(mut snap) = self.snapshot.write() {
            snap.queue = self.queue.clone();
            snap.current_index = self.current_index;
            snap.current_track = current_track;
            snap.is_playing = self.is_playing;
            snap.is_buffering = self.is_buffering;
            snap.play_mode = self.play_mode;
            snap.position_ms = pos;
            snap.duration_ms = self.duration_ms;
            snap.format_badge = self.format_badge.clone();
            snap.error_message = self.error_message.clone();
        }
        self.snapshot_version.fetch_add(1, Ordering::Release);
    }

    fn handle_command(&mut self, cmd: EngineCommand) {
        match cmd {
            EngineCommand::PlayTrack {
                track,
                queue,
                start_pos_ms,
                auto_play,
            } => {
                let effective_queue = if queue.is_empty() {
                    vec![track.clone()]
                } else {
                    queue
                };
                let idx = effective_queue
                    .iter()
                    .position(|t| t.id == track.id)
                    .unwrap_or(0);
                self.queue = effective_queue;
                self.current_index = Some(idx);
                self.open_current_track(start_pos_ms, auto_play, false);
            }
            EngineCommand::RestoreQueue {
                queue,
                index,
                position_ms,
            } => {
                self.queue = queue;
                if self.queue.is_empty() {
                    self.current_index = None;
                    self.duration_ms = 0;
                    self.position_base_ms = 0;
                    self.pending_restore_pos_ms = None;
                } else {
                    let safe_idx = index.min(self.queue.len() - 1);
                    self.current_index = Some(safe_idx);
                    self.duration_ms = self.queue[safe_idx].duration_ms;
                    self.position_base_ms = position_ms.max(0);
                    self.pending_restore_pos_ms = Some(position_ms.max(0));
                    self.format_badge = guess_badge_from_track(&self.queue[safe_idx]);
                }
                self.is_playing = false;
                self.is_buffering = false;
                self.decoder = None;
                self.next_decoder = None;
                self.next_index = None;
                if let Some(out) = &self.output {
                    out.ring().set_playing(false);
                    out.ring().clear();
                    out.ring().reset_consumed(0);
                }
                self.publish_snapshot();
            }
            EngineCommand::SetQueue {
                queue,
                current_index,
            } => {
                self.queue = queue;
                self.current_index = current_index.filter(|&i| i < self.queue.len());
                self.next_decoder = None;
                self.next_index = None;
                self.publish_snapshot();
            }
            EngineCommand::Play => {
                if self.decoder.is_none() && self.current_index.is_some() {
                    let pos = self
                        .pending_restore_pos_ms
                        .take()
                        .unwrap_or(self.position_base_ms);
                    self.open_current_track(pos, true, false);
                } else if self.decoder.is_some() {
                    self.is_playing = true;
                    if let Some(out) = &self.output {
                        out.ensure_started();
                        out.ring().set_playing(true);
                    }
                    self.publish_snapshot();
                    self.emit_event(EngineEvent::PlaybackStateChanged {
                        is_playing: true,
                        is_buffering: false,
                    });
                }
            }
            EngineCommand::Pause => {
                self.is_playing = false;
                if let Some(out) = &self.output {
                    out.ring().set_playing(false);
                }
                self.publish_snapshot();
                self.emit_event(EngineEvent::PlaybackStateChanged {
                    is_playing: false,
                    is_buffering: false,
                });
            }
            EngineCommand::TogglePlayPause => {
                if self.is_playing {
                    self.handle_command(EngineCommand::Pause);
                } else {
                    self.handle_command(EngineCommand::Play);
                }
            }
            EngineCommand::SkipNext => {
                self.advance_track(false);
            }
            EngineCommand::SkipPrevious => {
                if self.current_position_ms() > 3000 && self.decoder.is_some() {
                    self.handle_command(EngineCommand::SeekTo(0));
                    return;
                }
                if self.queue.is_empty() {
                    return;
                }
                let cur = self.current_index.unwrap_or(0);
                let prev = if cur == 0 {
                    self.queue.len() - 1
                } else {
                    cur - 1
                };
                self.current_index = Some(prev);
                self.open_current_track(0, true, false);
            }
            EngineCommand::SeekTo(ms) => {
                let clamped = ms.max(0);
                // A seek is an explicit user edit of the current deck. Cancel any
                // in-flight transition and discard the prefetched next deck; keeping
                // it alive would let the old transition promote the next song after
                // the seek target is reached.
                self.next_decoder = None;
                self.next_index = None;
                self.transition_active = false;
                self.transition_frames_done = 0;
                self.transition_frames_total = 0;
                self.eof_reached = false;
                self.next_stretcher.reset();
                self.next_decoded_buf.clear();
                self.next_resampled_buf.clear();
                self.transition_next_buf.clear();
                if let Some(dec) = &mut self.decoder {
                    match dec.seek_ms(clamped) {
                        Ok(actual) => {
                            self.position_base_ms = actual;
                            self.eof_reached = false;
                            self.pending_out.clear();
                            self.pending_offset = 0;
                            self.stem_processor.flush();
                            self.resampler.reset();
                            if let Some(out) = &self.output {
                                out.ring().clear();
                                out.ring().reset_consumed(0);
                            }
                        }
                        Err(err) => {
                            log::warn!("Seek failed: {err}");
                        }
                    }
                } else {
                    self.position_base_ms = clamped;
                    self.pending_restore_pos_ms = Some(clamped);
                }
                self.publish_snapshot();
            }
            EngineCommand::SetPlayMode(mode) => {
                self.play_mode = mode;
                self.next_decoder = None;
                self.next_index = None;
                self.publish_snapshot();
            }
            EngineCommand::SetSeamlessTransition(enabled) => {
                self.seamless_transition = enabled;
                if !enabled {
                    self.next_decoder = None;
                    self.next_index = None;
                }
            }
            EngineCommand::SetPreferredQuality(q) => {
                self.preferred_quality = q;
            }
            EngineCommand::SetQqSession(session) => {
                self.qq_session = session;
            }
            EngineCommand::PlayNextInQueue(track) => {
                if self.queue.is_empty() {
                    self.queue.push(track);
                    self.current_index = Some(0);
                    self.open_current_track(0, true, false);
                    return;
                }
                let cur = self.current_index.unwrap_or(0);
                if let Some(existing) = self.queue.iter().position(|t| t.id == track.id) {
                    if existing == cur {
                        return;
                    }
                    let item = self.queue.remove(existing);
                    let adjusted_cur = if existing < cur { cur - 1 } else { cur };
                    let insert_at = (adjusted_cur + 1).min(self.queue.len());
                    self.queue.insert(insert_at, item);
                    self.current_index = Some(adjusted_cur);
                } else {
                    let insert_at = (cur + 1).min(self.queue.len());
                    self.queue.insert(insert_at, track);
                }
                self.publish_snapshot();
            }
            EngineCommand::JumpToQueueIndex(idx) => {
                if idx < self.queue.len() {
                    self.current_index = Some(idx);
                    self.open_current_track(0, true, false);
                }
            }
            EngineCommand::RemoveFromQueue(idx) => {
                if idx >= self.queue.len() {
                    return;
                }
                self.queue.remove(idx);
                match self.current_index {
                    Some(cur) if cur == idx => {
                        if self.queue.is_empty() {
                            self.handle_command(EngineCommand::Stop);
                            return;
                        }
                        let next_idx = idx.min(self.queue.len() - 1);
                        self.current_index = Some(next_idx);
                        self.open_current_track(0, self.is_playing, false);
                    }
                    Some(cur) if idx < cur => {
                        self.current_index = Some(cur - 1);
                        self.publish_snapshot();
                    }
                    _ => self.publish_snapshot(),
                }
            }
            EngineCommand::Stop => {
                self.is_playing = false;
                self.is_buffering = false;
                self.decoder = None;
                self.next_decoder = None;
                self.next_index = None;
                self.current_index = None;
                self.queue.clear();
                self.position_base_ms = 0;
                self.duration_ms = 0;
                self.pending_out.clear();
                self.pending_offset = 0;
                self.stem_processor.reset();
                if let Some(out) = &self.output {
                    out.ring().set_playing(false);
                    out.ring().clear();
                    out.ring().reset_consumed(0);
                }
                self.publish_snapshot();
            }
        }
    }

    fn advance_track(&mut self, auto_transition: bool) {
        if self.queue.is_empty() {
            self.is_playing = false;
            if let Some(out) = &self.output {
                out.ring().set_playing(false);
            }
            self.publish_snapshot();
            return;
        }
        let next_idx = self.select_next_index(auto_transition);
        self.current_index = Some(next_idx);
        self.open_current_track(0, true, auto_transition);
    }

    fn select_next_index(&mut self, auto_transition: bool) -> usize {
        let cur = self.current_index.unwrap_or(0);
        if auto_transition && self.play_mode == PlayMode::Single {
            return cur;
        }
        if self.play_mode == PlayMode::Shuffle && self.queue.len() > 1 {
            let mut rng = rand::rng();
            let mut pick = rng.random_range(0..self.queue.len());
            if pick == cur {
                pick = (pick + 1) % self.queue.len();
            }
            pick
        } else {
            (cur + 1) % self.queue.len()
        }
    }

    /// Opens the upcoming track before the current decoder reaches EOF. Opening the
    /// decoder is deliberately done on the audio worker, not on the realtime callback;
    /// the ring buffer already contains enough audio to absorb normal network latency.
    fn prepare_next_decoder(&mut self) {
        if self.next_decoder.is_some() || self.queue.is_empty() {
            return;
        }
        let next_idx = self.select_next_index(true);
        let Some(track) = self.queue.get(next_idx).cloned() else {
            return;
        };
        let input = match self.resolve_audio_input(&track) {
            Ok(input) => input,
            Err(err) => {
                log::debug!("Gapless preload skipped for {}: {err}", track.id);
                return;
            }
        };
        match BusicDecoder::open(input) {
            Ok(mut decoder) => {
                let mut probe = Vec::new();
                let mut packet_count = 0usize;
                while packet_count < 12 && probe.len() < self.output_rate as usize * 8 {
                    match decoder.decode_next_stereo(&mut probe) {
                        Ok(DecodeStep::Frames { .. }) => packet_count += 1,
                        Ok(DecodeStep::Eof) | Err(_) => break,
                    }
                }
                self.next_analysis = analyze_bpm(&probe, decoder.info.sample_rate);
                self.next_stretcher = StreamingWsola::new(self.output_rate);
                let seek_ok = decoder.seek_ms(0).is_ok();
                self.next_index = Some(next_idx);
                self.next_decoder = Some(decoder);
                if !seek_ok {
                    self.next_prefetched = probe;
                    self.next_prefetch_offset = 0;
                }
            }
            Err(err) => {
                log::debug!("Gapless preload failed for {}: {err}", track.id);
            }
        }
    }

    /// Promotes the already-open next decoder while the output ring is empty. The
    /// output stream remains alive and no silence is inserted between tracks.
    fn promote_next_decoder(&mut self) -> bool {
        let Some(decoder) = self.next_decoder.take() else {
            return false;
        };
        let Some(next_idx) = self.next_index.take() else {
            return false;
        };
        let Some(track) = self.queue.get(next_idx).cloned() else {
            return false;
        };

        self.current_index = Some(next_idx);
        self.decoder = Some(decoder);
        self.current_analysis = self.next_analysis;
        self.next_analysis = TrackAnalysis::default();
        self.current_analysis_samples.clear();
        self.eof_reached = false;
        self.transition_active = false;
        self.position_base_ms = 0;
        self.duration_ms = track.duration_ms;
        self.format_badge = guess_badge_from_track(&track);
        self.transition_next_buf.clear();
        let remaining_stretched = self.next_stretcher.available_frames();
        if remaining_stretched > 0 {
            self.next_stretcher
                .pull_stereo(remaining_stretched, &mut self.transition_next_buf);
        }
        self.pending_out.clear();
        self.pending_out
            .extend_from_slice(&self.transition_next_buf);
        self.pending_offset = 0;
        self.stem_processor.flush();
        if let Some(decoder) = &self.decoder {
            self.resampler
                .reconfigure(decoder.info.sample_rate, self.output_rate);
            if decoder.info.duration_ms > 0 {
                self.duration_ms = decoder.info.duration_ms;
            }
            if !decoder.info.format_badge.is_empty() {
                self.format_badge = decoder.info.format_badge.clone();
            }
        }
        if let Some(out) = &self.output {
            // The ring is empty at this point, so resetting the consumed counter
            // keeps position reporting relative to the newly promoted track.
            out.ring().reset_consumed(0);
        }
        self.emit_event(EngineEvent::TrackChanged {
            track,
            auto_transition: true,
        });
        self.publish_snapshot();
        true
    }

    fn open_current_track(&mut self, start_pos_ms: i64, auto_play: bool, auto_transition: bool) {
        let Some(idx) = self.current_index else {
            return;
        };
        let Some(track) = self.queue.get(idx).cloned() else {
            return;
        };

        self.is_buffering = true;
        self.is_playing = false;
        self.eof_reached = false;
        self.error_message = None;
        self.pending_out.clear();
        self.pending_offset = 0;
        self.pending_restore_pos_ms = None;
        self.decoder = None;
        self.next_decoder = None;
        self.next_index = None;
        self.transition_active = false;
        self.transition_frames_done = 0;
        self.transition_frames_total = 0;
        self.next_prefetched.clear();
        self.next_prefetch_offset = 0;
        self.next_decoded_buf.clear();
        self.next_resampled_buf.clear();
        self.transition_next_buf.clear();
        self.next_stretcher.reset();
        self.current_analysis = TrackAnalysis::default();
        self.next_analysis = TrackAnalysis::default();
        self.current_analysis_samples.clear();
        self.position_base_ms = start_pos_ms.max(0);
        self.duration_ms = track.duration_ms;
        self.format_badge = guess_badge_from_track(&track);
        if let Some(out) = &self.output {
            out.ring().set_playing(false);
            out.ring().clear();
            out.ring().reset_consumed(0);
        }
        self.publish_snapshot();
        self.emit_event(EngineEvent::TrackChanged {
            track: track.clone(),
            auto_transition,
        });
        self.emit_event(EngineEvent::PlaybackStateChanged {
            is_playing: false,
            is_buffering: true,
        });

        let input = match self.resolve_audio_input(&track) {
            Ok(inp) => inp,
            Err(err) => {
                self.report_error(err);
                return;
            }
        };

        let mut decoder = match BusicDecoder::open(input) {
            Ok(dec) => dec,
            Err(err) => {
                self.report_error(err);
                return;
            }
        };

        if let Err(err) = self.ensure_output(decoder.info.sample_rate) {
            self.report_error(err);
            return;
        }

        if start_pos_ms > 0 {
            if let Ok(actual) = decoder.seek_ms(start_pos_ms) {
                self.position_base_ms = actual;
            }
        }
        if decoder.info.duration_ms > 0 {
            self.duration_ms = decoder.info.duration_ms;
        }
        if !decoder.info.format_badge.is_empty() {
            self.format_badge = decoder.info.format_badge.clone();
        }
        self.stem_processor.configure(decoder.info.sample_rate);
        self.resampler
            .reconfigure(decoder.info.sample_rate, self.output_rate);

        self.decoder = Some(decoder);
        self.is_buffering = false;
        self.is_playing = auto_play;

        if let Some(out) = &self.output {
            out.ring().reset_consumed(0);
            if auto_play {
                out.ensure_started();
                out.ring().set_playing(true);
            }
        }
        // Pre-fill ring buffer slightly so playback starts glitch-free.
        if auto_play {
            self.pump_audio();
        }

        self.publish_snapshot();
        self.emit_event(EngineEvent::PlaybackStateChanged {
            is_playing: self.is_playing,
            is_buffering: false,
        });
    }

    fn resolve_audio_input(&self, track: &AudioTrack) -> Result<AudioInput, String> {
        let uri = track.uri.trim();
        if uri.starts_with("netease://song/") || track.source == TrackSource::Netease {
            let song_id = track
                .netease_song_id
                .or_else(|| {
                    uri.strip_prefix("netease://song/")
                        .and_then(|s| s.split(['?', '#']).next())
                        .and_then(|s| s.parse::<i64>().ok())
                })
                .ok_or_else(|| "Invalid NetEase song ID".to_string())?;
            let resolved =
                NeteaseClient::global().resolve_song_url(song_id, Some(self.preferred_quality));
            let url = resolved
                .url
                .ok_or_else(|| "无法获取网易云音频播放地址（可能受版权或 VIP 限制）".to_string())?;
            let preferred_q = self.preferred_quality;
            let url_refresher: UrlRefresher = Arc::new(move || {
                let client = NeteaseClient::global();
                client.invalidate_song_url_cache(song_id);
                client
                    .resolve_song_url(song_id, Some(preferred_q))
                    .url
                    .ok_or_else(|| "无法刷新音频播放地址".to_string())
            });
            return Ok(AudioInput::HttpUrl {
                url,
                ext_hint: Some(resolved.audio_type).filter(|s| !s.is_empty()),
                url_refresher: Some(url_refresher),
            });
        }
        if uri.starts_with("qqmusic://song/") || track.source == TrackSource::QqMusic {
            let url = qqmusic::resolve_song_url(uri, self.qq_session.as_ref())?
                .ok_or_else(|| "无法获取 QQ 音乐播放地址（可能受版权或登录态限制）".to_string())?;
            let qq_uri = uri.to_string();
            let qq_sess = self.qq_session.clone();
            let url_refresher: UrlRefresher = Arc::new(move || {
                qqmusic::resolve_song_url(&qq_uri, qq_sess.as_ref())?
                    .ok_or_else(|| "无法刷新音频播放地址".to_string())
            });
            return Ok(AudioInput::HttpUrl {
                url,
                ext_hint: None,
                url_refresher: Some(url_refresher),
            });
        }
        if uri.starts_with("http://") || uri.starts_with("https://") {
            return Ok(AudioInput::HttpUrl {
                url: uri.to_string(),
                ext_hint: None,
                url_refresher: None,
            });
        }
        if uri.starts_with("content://") {
            if let Some(opener) = &self.content_opener {
                let file = opener(uri)?;
                let ext = track.file_path.as_deref().and_then(|p| {
                    PathBuf::from(p)
                        .extension()
                        .map(|e| e.to_string_lossy().to_string())
                });
                return Ok(AudioInput::OpenFile {
                    file,
                    ext_hint: ext,
                });
            }
            if let Some(path) = &track.file_path {
                return Ok(AudioInput::FilePath(PathBuf::from(path)));
            }
            return Err("Android ContentResolver bridge unavailable".to_string());
        }
        let path_str = uri.strip_prefix("file://").unwrap_or(uri);
        if PathBuf::from(path_str).exists() {
            return Ok(AudioInput::FilePath(PathBuf::from(path_str)));
        }
        if let Some(path) = &track.file_path {
            return Ok(AudioInput::FilePath(PathBuf::from(path)));
        }
        Err(format!("Audio source not found: {uri}"))
    }

    fn report_error(&mut self, err: String) {
        log::warn!("Playback error: {err}");
        self.is_buffering = false;
        self.is_playing = false;
        self.error_message = Some(err.clone());
        self.publish_snapshot();
        self.emit_event(EngineEvent::Error(err));
        self.emit_event(EngineEvent::PlaybackStateChanged {
            is_playing: false,
            is_buffering: false,
        });
    }

    fn emit_event(&self, evt: EngineEvent) {
        let _ = self.evt_tx.send(evt);
        let waker = self.event_waker.read().ok().and_then(|g| g.clone());
        if let Some(wake) = waker {
            wake();
        }
    }

    fn pump_audio(&mut self) {
        if self.seamless_transition
            && self.decoder.is_some()
            && !self.eof_reached
            && self.duration_ms > 0
            && self.current_position_ms() >= self.duration_ms.saturating_sub(12_000)
        {
            self.prepare_next_decoder();
        }

        let Some(out) = &self.output else {
            return;
        };
        let ring = Arc::clone(out.ring());

        // First push any leftover samples from the previous decoded chunk.
        if self.pending_offset < self.pending_out.len() {
            let written = ring.push_stereo(&self.pending_out[self.pending_offset..]);
            self.pending_offset += written;
            if self.pending_offset < self.pending_out.len() {
                return;
            }
            self.pending_out.clear();
            self.pending_offset = 0;
        }

        // Keep ring buffer comfortably filled (~250 ms target).
        let target_frames = (self.output_rate as usize / 4).max(4096);
        while ring.buffered_frames() < target_frames {
            if self.eof_reached {
                if ring.buffered_frames() == 0 {
                    if self.promote_next_decoder() {
                        // Continue filling the same ring buffer iteratively. Do not
                        // recurse through pump_audio: short tracks could otherwise
                        // grow the stack while looping.
                        continue;
                    }
                    self.advance_track(true);
                }
                break;
            }

            self.decoded_buf.clear();
            let decode_result = {
                let Some(dec) = self.decoder.as_mut() else {
                    break;
                };
                let sample_rate = dec.info.sample_rate;
                let result = dec.decode_next_stereo(&mut self.decoded_buf);
                (result, sample_rate)
            };
            match decode_result.0 {
                Ok(DecodeStep::Frames { .. }) => {
                    let sr = decode_result.1;
                    if self.current_analysis.bpm.is_none()
                        && self.current_analysis_samples.len() < 48_000 * 2 * 8
                    {
                        self.current_analysis_samples
                            .extend_from_slice(&self.decoded_buf);
                        self.current_analysis = analyze_bpm(&self.current_analysis_samples, sr);
                    }
                    self.resampler.reconfigure(sr, self.output_rate);

                    self.stem_buf.clear();
                    self.stem_processor
                        .process_stereo(&self.decoded_buf, &mut self.stem_buf);
                    if self.stem_buf.is_empty() {
                        continue;
                    }
                    self.resampled_buf.clear();
                    self.resampler
                        .process(&self.stem_buf, &mut self.resampled_buf);

                    let transition_start = self.duration_ms > 0
                        && self.current_position_ms() >= self.duration_ms.saturating_sub(8_000);
                    if self.seamless_transition
                        && self.next_decoder.is_some()
                        && (self.transition_active || transition_start)
                    {
                        if !self.transition_active {
                            self.transition_active = true;
                            self.transition_frames_done = 0;
                            self.transition_frames_total = (self.output_rate as usize * 8).max(1);
                            self.emit_event(EngineEvent::TransitionStarted);
                            if let (Some(from), Some(to)) =
                                (self.current_analysis.bpm, self.next_analysis.bpm)
                            {
                                self.next_stretcher.set_ratio((from / to).clamp(0.94, 1.06));
                            } else {
                                self.next_stretcher.set_ratio(1.0);
                            }
                            // Snap the incoming material to its next detected beat when
                            // a reliable grid exists. Unknown BPM safely starts at frame 0.
                            self.next_prefetch_offset =
                                next_beat_frame(self.next_prefetch_offset, self.next_analysis);
                            // Seek the incoming deck to the detected beat grid. With no
                            // reliable BPM, next_beat_frame leaves the offset at zero.
                            if self.next_prefetch_offset > 0 {
                                let beat_ms = (self.next_prefetch_offset as i64 * 1000)
                                    / self.output_rate.max(1) as i64;
                                if let Some(next) = self.next_decoder.as_mut() {
                                    let _ = next.seek_ms(beat_ms);
                                }
                            }
                        }
                        let current_frames = self.resampled_buf.len() / 2;
                        // Feed a persistent WSOLA state until it can supply the whole
                        // current block. This keeps its overlap and phase continuous
                        // across decoder packets.
                        while self.next_stretcher.available_frames() < current_frames {
                            self.next_decoded_buf.clear();
                            let (next_result, next_sr) = {
                                let Some(next) = self.next_decoder.as_mut() else {
                                    break;
                                };
                                let sr = next.info.sample_rate;
                                (next.decode_next_stereo(&mut self.next_decoded_buf), sr)
                            };
                            if !matches!(next_result, Ok(DecodeStep::Frames { .. })) {
                                break;
                            }
                            self.next_resampler.reconfigure(next_sr, self.output_rate);
                            self.next_resampled_buf.clear();
                            self.next_resampler
                                .process(&self.next_decoded_buf, &mut self.next_resampled_buf);
                            self.next_stretcher.push_stereo(&self.next_resampled_buf);
                        }
                        self.transition_next_buf.clear();
                        let stretched_frames = self
                            .next_stretcher
                            .pull_stereo(current_frames, &mut self.transition_next_buf);
                        if stretched_frames == current_frames {
                            let mixed = mix_equal_power(
                                &self.resampled_buf,
                                &self.transition_next_buf,
                                self.transition_frames_done,
                                self.transition_frames_total,
                            );
                            self.transition_frames_done += mixed.len() / 2;
                            let written = ring.push_stereo(&mixed);
                            if written < mixed.len() {
                                self.pending_out.clear();
                                self.pending_out.extend_from_slice(&mixed[written..]);
                                self.pending_offset = 0;
                                break;
                            }
                            if self.transition_frames_done >= self.transition_frames_total {
                                self.eof_reached = true;
                            }
                        } else {
                            // WSOLA's initial lookahead is not ready yet. Keep the
                            // outgoing deck continuous and wait for the next block;
                            // never mix a short buffer with implicit zero samples.
                            let written = ring.push_stereo(&self.resampled_buf);
                            if written < self.resampled_buf.len() {
                                self.pending_out.clear();
                                self.pending_out
                                    .extend_from_slice(&self.resampled_buf[written..]);
                                self.pending_offset = 0;
                                break;
                            }
                        }
                    } else {
                        let written = ring.push_stereo(&self.resampled_buf);
                        if written < self.resampled_buf.len() {
                            self.pending_out.clear();
                            self.pending_out
                                .extend_from_slice(&self.resampled_buf[written..]);
                            self.pending_offset = 0;
                            break;
                        }
                    }
                }
                Ok(DecodeStep::Eof) => {
                    self.eof_reached = true;
                    self.stem_buf.clear();
                    self.stem_processor.drain(&mut self.stem_buf);
                    if !self.stem_buf.is_empty() {
                        self.resampled_buf.clear();
                        self.resampler
                            .process(&self.stem_buf, &mut self.resampled_buf);
                        let written = ring.push_stereo(&self.resampled_buf);
                        if written < self.resampled_buf.len() {
                            self.pending_out.clear();
                            self.pending_out
                                .extend_from_slice(&self.resampled_buf[written..]);
                            self.pending_offset = 0;
                        }
                    }
                    if ring.buffered_frames() == 0 && self.pending_out.is_empty() {
                        self.advance_track(true);
                    }
                    break;
                }
                Err(err) => {
                    self.report_error(err);
                    break;
                }
            }
        }
    }
}

fn guess_badge_from_track(track: &AudioTrack) -> String {
    let candidate = track.file_path.as_deref().unwrap_or(&track.uri);
    let lower = candidate.to_ascii_lowercase();
    if lower.ends_with(".flac") {
        "FLAC".to_string()
    } else if lower.ends_with(".mp3") {
        "MP3".to_string()
    } else if lower.ends_with(".m4a") || lower.ends_with(".mp4") {
        "M4A".to_string()
    } else if lower.ends_with(".wav") {
        "WAV".to_string()
    } else if lower.ends_with(".ogg") {
        "OGG".to_string()
    } else if lower.ends_with(".aac") {
        "AAC".to_string()
    } else if track.source == TrackSource::Netease || track.source == TrackSource::QqMusic {
        "HQ".to_string()
    } else {
        "AUDIO".to_string()
    }
}
