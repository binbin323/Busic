use std::collections::HashMap;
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

use crate::breeze::model::BreezeModel;
use crate::breeze::{BreezeStemProcessor, ModelBytesLoader};
use crate::decoder::{AudioInput, BusicDecoder, DecodeStep, LinearResampler, UrlRefresher};
use crate::output::AudioOutput;
use crate::transition::mel::{ANALYSIS_SAMPLE_RATE, resample_mono_sinc};
use crate::transition::models::AutoMixAnalyzer;
use crate::transition::{
    AutoMixModelLoaders, DjCrossoverMixer, StreamingWsola, TrackAnalysis, TransitionInfo,
    TransitionPlan, incoming_vocal_gain_at, outgoing_vocal_gain_at, plan_transition,
    tempo_ratio_at_progress,
};

/// Start preloading and analyzing the next track this many milliseconds before track end.
const PRELOAD_LEAD_MS: i64 = 22_000;
/// Maximum mono rolling buffer duration kept for the currently playing track (seconds).
const CURRENT_MONO_MAX_SECS: usize = 24;
/// Chunk trimmed when the rolling mono buffer exceeds `CURRENT_MONO_MAX_SECS`.
const CURRENT_MONO_TRIM_SECS: usize = 6;
/// Maximum stereo samples decoded during background next-track prefetch (~8.8 MB cap).
const MAX_PREFETCH_STEREO_SAMPLES: usize = 2_200_000;
/// Maximum seconds decoded during background next-track prefetch.
const MAX_PREFETCH_SECS: usize = 22;
/// Bounded in-memory cache of analyzed tracks to avoid redundant ONNX inference on replay.
const ANALYSIS_CACHE_LIMIT: usize = 64;

/// Platform hook for opening Android `content://` URIs as seekable files.
pub type ContentOpener = Arc<dyn Fn(&str) -> Result<File, String> + Send + Sync>;

/// Optional callback invoked when the engine emits a discrete state/track/error event,
/// used by GUI frontends to immediately wake their render loop while idle/paused.
pub type EventWaker = Arc<dyn Fn() + Send + Sync>;

/// Optional callback invoked when the engine publishes a new [`PlaybackSnapshot`] along with its
/// monotonically increasing snapshot version, enabling background media-session sync even while a
/// GUI frontend's render loop is suspended.
pub type SnapshotListener = Arc<dyn Fn(&PlaybackSnapshot, u64) + Send + Sync>;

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
    /// Monotonically incremented whenever playback jumps discontinuously (seek, track open/switch, restore).
    pub seek_generation: u64,
    pub format_badge: String,
    pub error_message: Option<String>,
}

#[derive(Debug, Clone)]
pub enum EngineEvent {
    TrackChanged {
        track: AudioTrack,
        auto_transition: bool,
        /// `true` when this automatic switch concluded an active AutoMix crossfade/transition.
        automix: bool,
    },
    TransitionStarted(TransitionInfo),
    TransitionEnded,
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

enum AutoMixJob {
    AnalyzeCurrent {
        generation: u64,
        track_id: String,
        mono: Vec<f32>,
        sample_rate: u32,
        window_start_ms: f64,
        is_tail_refresh: bool,
        want_live_breeze: bool,
    },
    PrepareNext {
        generation: u64,
        track_index: usize,
        track: AudioTrack,
        preferred_quality: NeteaseQuality,
        qq_session: Option<QqMusicSession>,
        content_opener: Option<ContentOpener>,
        want_live_breeze: bool,
    },
}

enum AutoMixResult {
    CurrentAnalyzed {
        generation: u64,
        track_id: String,
        analysis: TrackAnalysis,
        is_tail_refresh: bool,
        live_breeze: Option<BreezeModel>,
    },
    NextPrepared {
        generation: u64,
        track_index: usize,
        track_id: String,
        decoder: BusicDecoder,
        sample_rate: u32,
        duration_ms: i64,
        format_badge: String,
        prefetched_pcm: Vec<f32>,
        vocals_pcm: Vec<f32>,
        analysis: TrackAnalysis,
        breeze_fast_for_live: bool,
        live_breeze: Option<BreezeModel>,
    },
    NextPrepareFailed {
        generation: u64,
        track_index: usize,
        track_id: String,
    },
}

struct PreparedNextDeck {
    index: usize,
    track_id: String,
    decoder: BusicDecoder,
    sample_rate: u32,
    duration_ms: i64,
    format_badge: String,
    prefetched_pcm: Vec<f32>,
    prefetch_offset: usize,
    vocals_pcm: Vec<f32>,
    analysis: TrackAnalysis,
    breeze_fast_for_live: bool,
    source_cursor_frames: f64,
    eof: bool,
}

pub struct BusicAudioEngine {
    tx: Sender<EngineCommand>,
    snapshot: Arc<RwLock<PlaybackSnapshot>>,
    live_position_ms: Arc<AtomicI64>,
    snapshot_version: Arc<AtomicU64>,
    events: Arc<std::sync::Mutex<Receiver<EngineEvent>>>,
    event_waker: Arc<RwLock<Option<EventWaker>>>,
    snapshot_listener: Arc<RwLock<Option<SnapshotListener>>>,
}

impl BusicAudioEngine {
    pub fn start(
        content_opener: Option<ContentOpener>,
        breeze_loader: Option<ModelBytesLoader>,
        mut automix_loaders: AutoMixModelLoaders,
        initial_quality: NeteaseQuality,
    ) -> Self {
        if automix_loaders.breeze.is_none() {
            automix_loaders.breeze = breeze_loader.clone();
        }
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
        let snapshot_listener: Arc<RwLock<Option<SnapshotListener>>> = Arc::new(RwLock::new(None));
        let worker_listener = Arc::clone(&snapshot_listener);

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
                    worker_listener,
                    content_opener,
                    breeze_loader,
                    automix_loaders,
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
            snapshot_listener,
        }
    }

    pub fn set_event_waker(&self, waker: EventWaker) {
        if let Ok(mut guard) = self.event_waker.write() {
            *guard = Some(waker);
        }
    }

    pub fn set_snapshot_listener(&self, listener: SnapshotListener) {
        if let Ok(mut guard) = self.snapshot_listener.write() {
            *guard = Some(listener);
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
    snapshot_listener: Arc<RwLock<Option<SnapshotListener>>>,
    content_opener: Option<ContentOpener>,
    preferred_quality: NeteaseQuality,
    qq_session: Option<QqMusicSession>,
    output: Option<AudioOutput>,
    output_rate: u32,
    decoder: Option<BusicDecoder>,
    current_prefetched: Vec<f32>,
    current_prefetch_offset: usize,
    current_source_rate: u32,
    current_decoded_pos_ms: f64,

    stem_processor: BreezeStemProcessor,
    resampler: LinearResampler,
    next_resampler: LinearResampler,
    next_stretcher: StreamingWsola,
    dj_mixer: DjCrossoverMixer,

    // Background AutoMix worker handles network opens, intro decoding, and ONNX inference
    // without ever blocking `pump_audio`'s real-time refill loop.
    automix_tx: Sender<AutoMixJob>,
    automix_rx: Receiver<AutoMixResult>,
    analysis_gen: Arc<AtomicU64>,
    preload_gen: Arc<AtomicU64>,
    analysis_cache: HashMap<String, TrackAnalysis>,

    current_analysis: TrackAnalysis,
    current_mono_buf: Vec<f32>,
    current_mono_start_ms: f64,
    current_mono_rate: u32,
    current_initial_analyzed: bool,
    current_tail_refreshed: bool,
    current_analysis_in_flight: bool,

    next_deck: Option<PreparedNextDeck>,
    preload_in_flight: bool,
    preload_failed_for: Option<(String, usize)>,
    transition_plan: Option<TransitionPlan>,
    transition_active: bool,
    transition_use_wsola: bool,
    transition_frames_done: usize,
    transition_frames_total: usize,
    transition_start_underruns: u64,

    next_decoded_buf: Vec<f32>,
    next_resampled_buf: Vec<f32>,
    next_linear_buf: Vec<f32>,
    next_linear_offset: usize,
    transition_next_buf: Vec<f32>,
    mixed_buf: Vec<f32>,

    queue: Vec<AudioTrack>,
    current_index: Option<usize>,
    play_mode: PlayMode,
    seamless_transition: bool,
    is_playing: bool,
    is_buffering: bool,
    eof_reached: bool,
    position_base_ms: i64,
    duration_ms: i64,
    seek_generation: u64,
    last_snapshot_at: std::time::Instant,
    last_snapshot_pos_ms: i64,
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
    #[allow(clippy::too_many_arguments)]
    fn new(
        rx: Receiver<EngineCommand>,
        evt_tx: Sender<EngineEvent>,
        snapshot: Arc<RwLock<PlaybackSnapshot>>,
        live_position_ms: Arc<AtomicI64>,
        snapshot_version: Arc<AtomicU64>,
        event_waker: Arc<RwLock<Option<EventWaker>>>,
        snapshot_listener: Arc<RwLock<Option<SnapshotListener>>>,
        content_opener: Option<ContentOpener>,
        breeze_loader: Option<ModelBytesLoader>,
        automix_loaders: AutoMixModelLoaders,
        initial_quality: NeteaseQuality,
    ) -> Self {
        let (automix_tx, job_rx) = mpsc::channel();
        let (res_tx, automix_rx) = mpsc::channel();
        let analysis_gen = Arc::new(AtomicU64::new(1));
        let preload_gen = Arc::new(AtomicU64::new(1));
        let worker_a_gen = Arc::clone(&analysis_gen);
        let worker_p_gen = Arc::clone(&preload_gen);

        let _ = std::thread::Builder::new()
            .name("busic-automix-worker".to_string())
            .spawn(move || {
                run_automix_worker(automix_loaders, job_rx, res_tx, worker_a_gen, worker_p_gen);
            });

        Self {
            rx,
            evt_tx,
            snapshot,
            live_position_ms,
            snapshot_version,
            event_waker,
            snapshot_listener,
            content_opener,
            preferred_quality: initial_quality,
            qq_session: None,
            output: None,
            output_rate: 48_000,
            decoder: None,
            current_prefetched: Vec::new(),
            current_prefetch_offset: 0,
            current_source_rate: 44_100,
            current_decoded_pos_ms: 0.0,
            stem_processor: BreezeStemProcessor::new(breeze_loader),
            resampler: LinearResampler::new(44_100, 48_000),
            next_resampler: LinearResampler::new(44_100, 48_000),
            next_stretcher: StreamingWsola::new(48_000),
            dj_mixer: DjCrossoverMixer::new(48_000),
            automix_tx,
            automix_rx,
            analysis_gen,
            preload_gen,
            analysis_cache: HashMap::new(),
            current_analysis: TrackAnalysis::default(),
            current_mono_buf: Vec::new(),
            current_mono_start_ms: 0.0,
            current_mono_rate: 44_100,
            current_initial_analyzed: false,
            current_tail_refreshed: false,
            current_analysis_in_flight: false,
            next_deck: None,
            preload_in_flight: false,
            preload_failed_for: None,
            transition_plan: None,
            transition_active: false,
            transition_use_wsola: false,
            transition_frames_done: 0,
            transition_frames_total: 0,
            transition_start_underruns: 0,
            next_decoded_buf: Vec::with_capacity(8192),
            next_resampled_buf: Vec::with_capacity(8192),
            next_linear_buf: Vec::with_capacity(8192),
            next_linear_offset: 0,
            transition_next_buf: Vec::with_capacity(8192),
            mixed_buf: Vec::with_capacity(8192),
            queue: Vec::new(),
            current_index: None,
            play_mode: PlayMode::Order,
            seamless_transition: true,
            is_playing: false,
            is_buffering: false,
            eof_reached: false,
            position_base_ms: 0,
            duration_ms: 0,
            seek_generation: 0,
            last_snapshot_at: std::time::Instant::now(),
            last_snapshot_pos_ms: 0,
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
            let mut got_cmd = false;
            while let Ok(cmd) = self.rx.try_recv() {
                got_cmd = true;
                self.handle_command(cmd);
            }
            self.poll_automix_results();

            if self.is_playing && (self.decoder.is_some() || self.current_has_prefetched()) {
                self.pump_audio();
                let cur_pos = self.current_position_ms();
                self.live_position_ms.store(cur_pos, Ordering::Relaxed);
                let elapsed_ms = self.last_snapshot_at.elapsed().as_millis() as i64;
                if elapsed_ms >= 5_000 {
                    let expected_pos = self.last_snapshot_pos_ms + elapsed_ms;
                    if (cur_pos - expected_pos).abs() >= 350 {
                        self.publish_snapshot();
                    }
                }
                if !got_cmd {
                    std::thread::sleep(Duration::from_millis(6));
                }
            } else {
                match self.rx.recv_timeout(Duration::from_millis(80)) {
                    Ok(cmd) => self.handle_command(cmd),
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        }
    }

    fn current_track_id(&self) -> Option<String> {
        self.current_index
            .and_then(|i| self.queue.get(i))
            .map(|t| t.id.clone())
    }

    fn current_has_prefetched(&self) -> bool {
        self.current_prefetch_offset + 1 < self.current_prefetched.len()
    }

    fn ensure_output(&mut self, preferred_rate: u32) -> Result<(), String> {
        if self.output.is_none() {
            let out = AudioOutput::open(preferred_rate)?;
            self.output_rate = out.sample_rate();
            self.next_stretcher.reconfigure(self.output_rate);
            self.dj_mixer.reconfigure(self.output_rate);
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
        let pos = (self.position_base_ms + elapsed_ms).max(0);
        if self.duration_ms > 0 {
            pos.min(self.duration_ms)
        } else {
            pos
        }
    }

    fn cancel_transition_and_preload(&mut self, emit_cancel: bool) {
        let was_active = self.transition_active;
        self.preload_gen.fetch_add(1, Ordering::Release);
        self.next_deck = None;
        self.preload_in_flight = false;
        self.preload_failed_for = None;
        self.transition_plan = None;
        self.transition_active = false;
        self.transition_use_wsola = false;
        self.transition_frames_done = 0;
        self.transition_frames_total = 0;
        self.next_stretcher.reset();
        self.next_resampler.reset();
        self.dj_mixer.reset();
        self.next_decoded_buf.clear();
        self.next_resampled_buf.clear();
        self.next_linear_buf.clear();
        self.next_linear_offset = 0;
        self.transition_next_buf.clear();
        self.mixed_buf.clear();
        self.stem_processor.set_automix_override(None);
        if was_active && emit_cancel {
            self.emit_event(EngineEvent::TransitionEnded);
        }
    }

    fn reset_current_analysis(&mut self) {
        self.analysis_gen.fetch_add(1, Ordering::Release);
        self.current_analysis = TrackAnalysis::default();
        self.current_mono_buf.clear();
        self.current_mono_start_ms = 0.0;
        self.current_initial_analyzed = false;
        self.current_tail_refreshed = false;
        self.current_analysis_in_flight = false;
    }

    fn cache_analysis(&mut self, track_id: &str, analysis: &TrackAnalysis) {
        if self.analysis_cache.len() >= ANALYSIS_CACHE_LIMIT
            && !self.analysis_cache.contains_key(track_id)
        {
            if let Some(first_key) = self.analysis_cache.keys().next().cloned() {
                self.analysis_cache.remove(&first_key);
            }
        }
        self.analysis_cache
            .insert(track_id.to_string(), analysis.clone());
    }

    fn refresh_transition_plan(&mut self) {
        if self.transition_active {
            return;
        }
        let Some(next) = &self.next_deck else {
            self.transition_plan = None;
            return;
        };
        let mut plan = plan_transition(
            &self.current_analysis,
            &next.analysis,
            self.duration_ms,
            self.current_decoded_pos_ms.round() as i64,
            next.duration_ms,
            !next.vocals_pcm.is_empty(),
            next.breeze_fast_for_live && self.stem_processor.has_model(),
        );
        // Keep the entire crossfade inside `prefetched_pcm` (RAM) so incoming HTTP or slow
        // storage reads can never stall the real-time audio worker mid-transition.
        let prefetched_ms =
            (next.prefetched_pcm.len() / 2) as f64 * 1000.0 / next.sample_rate.max(1) as f64;
        if prefetched_ms >= 3_500.0 {
            let stretch_headroom = plan.initial_tempo_ratio.max(1.0) as f64 + 0.04;
            let needed = plan.cue_in_ms + plan.duration_ms * stretch_headroom + 600.0;
            if needed > prefetched_ms {
                let max_cue = (prefetched_ms - plan.duration_ms * stretch_headroom - 600.0)
                    .max(next.analysis.first_active_ms.min(2_000.0));
                plan.cue_in_ms = plan.cue_in_ms.min(max_cue).max(0.0);
                let avail_for_dur =
                    ((prefetched_ms - plan.cue_in_ms - 600.0) / stretch_headroom).max(1_200.0);
                if plan.duration_ms > avail_for_dur {
                    plan.duration_ms = avail_for_dur;
                    if self.duration_ms > 0 {
                        let min_cue_out = (self.duration_ms as f64 - plan.duration_ms - 250.0)
                            .max(self.current_decoded_pos_ms);
                        plan.cue_out_ms = plan.cue_out_ms.max(min_cue_out);
                    }
                }
            }
        }
        self.transition_plan = Some(plan);
    }

    fn poll_automix_results(&mut self) {
        while let Ok(res) = self.automix_rx.try_recv() {
            match res {
                AutoMixResult::CurrentAnalyzed {
                    generation,
                    track_id,
                    analysis,
                    is_tail_refresh,
                    live_breeze,
                } => {
                    if let Some(model) = live_breeze {
                        self.stem_processor.install_preloaded_model(model);
                    }
                    if generation != self.analysis_gen.load(Ordering::Acquire) {
                        continue;
                    }
                    self.current_analysis_in_flight = false;
                    if self.current_track_id().as_deref() != Some(track_id.as_str()) {
                        continue;
                    }
                    self.current_analysis.merge_from(analysis);
                    if is_tail_refresh {
                        self.current_tail_refreshed = true;
                    } else {
                        self.current_initial_analyzed = true;
                    }
                    let snapshot_analysis = self.current_analysis.clone();
                    self.cache_analysis(&track_id, &snapshot_analysis);
                    self.refresh_transition_plan();
                }
                AutoMixResult::NextPrepared {
                    generation,
                    track_index,
                    track_id,
                    decoder,
                    sample_rate,
                    duration_ms,
                    format_badge,
                    prefetched_pcm,
                    vocals_pcm,
                    analysis,
                    breeze_fast_for_live,
                    live_breeze,
                } => {
                    if let Some(model) = live_breeze {
                        self.stem_processor.install_preloaded_model(model);
                    }
                    if generation != self.preload_gen.load(Ordering::Acquire) {
                        continue;
                    }
                    self.preload_in_flight = false;
                    if self.queue.get(track_index).map(|t| t.id.as_str()) != Some(track_id.as_str())
                    {
                        continue;
                    }
                    self.cache_analysis(&track_id, &analysis);
                    self.next_deck = Some(PreparedNextDeck {
                        index: track_index,
                        track_id,
                        decoder,
                        sample_rate,
                        duration_ms,
                        format_badge,
                        prefetched_pcm,
                        prefetch_offset: 0,
                        vocals_pcm,
                        analysis,
                        breeze_fast_for_live,
                        source_cursor_frames: 0.0,
                        eof: false,
                    });
                    self.refresh_transition_plan();
                }
                AutoMixResult::NextPrepareFailed {
                    generation,
                    track_index,
                    track_id,
                } => {
                    if generation != self.preload_gen.load(Ordering::Acquire) {
                        continue;
                    }
                    self.preload_in_flight = false;
                    self.preload_failed_for = Some((track_id, track_index));
                }
            }
        }
    }

    fn wake_ui(&self) {
        let waker = self.event_waker.read().ok().and_then(|g| g.clone());
        if let Some(wake) = waker {
            wake();
        }
    }

    fn publish_snapshot(&mut self) {
        let current_track = self
            .current_index
            .and_then(|idx| self.queue.get(idx))
            .cloned();
        let pos = self.current_position_ms();
        self.live_position_ms.store(pos, Ordering::Relaxed);
        self.last_snapshot_at = std::time::Instant::now();
        self.last_snapshot_pos_ms = pos;
        let listener = self.snapshot_listener.read().ok().and_then(|g| g.clone());
        let mut snap_for_listener = None;
        if let Ok(mut snap) = self.snapshot.write() {
            snap.queue = self.queue.clone();
            snap.current_index = self.current_index;
            snap.current_track = current_track;
            snap.is_playing = self.is_playing;
            snap.is_buffering = self.is_buffering;
            snap.play_mode = self.play_mode;
            snap.position_ms = pos;
            snap.duration_ms = self.duration_ms;
            snap.seek_generation = self.seek_generation;
            snap.format_badge = self.format_badge.clone();
            snap.error_message = self.error_message.clone();
            if listener.is_some() {
                snap_for_listener = Some(snap.clone());
            }
        }
        let new_ver = self.snapshot_version.fetch_add(1, Ordering::Release) + 1;
        self.wake_ui();
        if let (Some(cb), Some(snap)) = (listener, snap_for_listener) {
            cb(&snap, new_ver);
        }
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
                self.current_prefetched.clear();
                self.current_prefetch_offset = 0;
                self.cancel_transition_and_preload(true);
                self.reset_current_analysis();
                if let Some(out) = &self.output {
                    out.ring().set_playing(false);
                    out.ring().clear();
                    out.ring().reset_consumed(0);
                }
                self.seek_generation = self.seek_generation.wrapping_add(1);
                self.publish_snapshot();
            }
            EngineCommand::SetQueue {
                queue,
                current_index,
            } => {
                self.queue = queue;
                self.current_index = current_index.filter(|&i| i < self.queue.len());
                self.cancel_transition_and_preload(true);
                self.publish_snapshot();
            }
            EngineCommand::Play => {
                if self.decoder.is_none()
                    && !self.current_has_prefetched()
                    && self.current_index.is_some()
                {
                    let pos = self
                        .pending_restore_pos_ms
                        .take()
                        .unwrap_or(self.position_base_ms.max(0));
                    self.open_current_track(pos, true, false);
                } else if self.decoder.is_some() || self.current_has_prefetched() {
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
                let Some(prev) = select_previous_index(self.queue.len(), self.current_index) else {
                    return;
                };
                self.current_index = Some(prev);
                self.open_current_track(0, true, false);
            }
            EngineCommand::SeekTo(ms) => {
                let clamped = ms.max(0);
                self.cancel_transition_and_preload(true);
                self.eof_reached = false;
                // Keep cached BPM/key if we already know them, but clear the rolling mono
                // buffer so a post-seek tail refresh uses contiguous phase-accurate audio.
                self.analysis_gen.fetch_add(1, Ordering::Release);
                self.current_analysis_in_flight = false;
                self.current_mono_buf.clear();
                self.current_mono_start_ms = clamped as f64;
                self.current_tail_refreshed = false;

                if let Some(dec) = &mut self.decoder {
                    match dec.seek_ms(clamped) {
                        Ok(actual) => {
                            self.current_prefetched.clear();
                            self.current_prefetch_offset = 0;
                            self.position_base_ms = actual;
                            self.current_decoded_pos_ms = actual as f64;
                            self.current_mono_start_ms = actual as f64;
                            self.eof_reached = false;
                            self.pending_out.clear();
                            self.pending_offset = 0;
                            self.stem_processor.flush();
                            self.resampler.reset();
                            if let Some(out) = &self.output {
                                out.ring().clear();
                                out.ring().reset_consumed(0);
                            }
                            self.seek_generation = self.seek_generation.wrapping_add(1);
                        }
                        Err(err) => {
                            log::warn!("Seek failed: {err}");
                        }
                    }
                } else {
                    self.position_base_ms = clamped;
                    self.current_decoded_pos_ms = clamped as f64;
                    self.pending_restore_pos_ms = Some(clamped);
                    self.seek_generation = self.seek_generation.wrapping_add(1);
                }
                self.publish_snapshot();
            }
            EngineCommand::SetPlayMode(mode) => {
                self.play_mode = mode;
                self.cancel_transition_and_preload(true);
                self.publish_snapshot();
            }
            EngineCommand::SetSeamlessTransition(enabled) => {
                self.seamless_transition = enabled;
                if !enabled {
                    self.cancel_transition_and_preload(true);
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
                // Upcoming track changed; discard any stale preloaded deck or in-flight transition.
                self.cancel_transition_and_preload(true);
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
                        self.cancel_transition_and_preload(true);
                        self.publish_snapshot();
                    }
                    _ => {
                        self.cancel_transition_and_preload(true);
                        self.publish_snapshot();
                    }
                }
            }
            EngineCommand::Stop => {
                self.is_playing = false;
                self.is_buffering = false;
                self.decoder = None;
                self.current_prefetched.clear();
                self.current_prefetch_offset = 0;
                self.cancel_transition_and_preload(true);
                self.reset_current_analysis();
                self.current_index = None;
                self.queue.clear();
                self.position_base_ms = 0;
                self.current_decoded_pos_ms = 0.0;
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
            self.cancel_transition_and_preload(true);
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

    fn maybe_schedule_preload(&mut self) {
        if !self.seamless_transition
            || self.next_deck.is_some()
            || self.preload_in_flight
            || self.eof_reached
            || self.queue.is_empty()
            || self.duration_ms <= 0
        {
            return;
        }
        let lead = if self.duration_ms < 28_000 {
            (self.duration_ms / 2).max(4_000)
        } else {
            PRELOAD_LEAD_MS
        };
        if self.current_decoded_pos_ms < (self.duration_ms - lead).max(0) as f64 {
            return;
        }

        let next_idx = self.select_next_index(true);
        let Some(track) = self.queue.get(next_idx).cloned() else {
            return;
        };
        if self
            .preload_failed_for
            .as_ref()
            .is_some_and(|(id, idx)| id == &track.id && *idx == next_idx)
        {
            return;
        }

        let generation = self.preload_gen.fetch_add(1, Ordering::AcqRel) + 1;
        self.preload_in_flight = true;
        let _ = self.automix_tx.send(AutoMixJob::PrepareNext {
            generation,
            track_index: next_idx,
            track,
            preferred_quality: self.preferred_quality,
            qq_session: self.qq_session.clone(),
            content_opener: self.content_opener.clone(),
            want_live_breeze: !self.stem_processor.has_model(),
        });
    }

    fn record_current_mono_and_maybe_analyze(&mut self, stereo: &[f32], sample_rate: u32) {
        if !self.seamless_transition || sample_rate == 0 || stereo.len() < 2 {
            return;
        }
        let frames = stereo.len() / 2;
        let chunk_ms = frames as f64 * 1000.0 / sample_rate as f64;
        let chunk_start_ms = (self.current_decoded_pos_ms - chunk_ms).max(0.0);
        if self.current_mono_rate != sample_rate {
            self.current_mono_buf.clear();
            self.current_mono_rate = sample_rate;
            self.current_mono_start_ms = chunk_start_ms;
        }
        if self.current_mono_buf.is_empty() {
            self.current_mono_start_ms = chunk_start_ms;
        }
        self.current_mono_buf.reserve(frames);
        for pair in stereo.chunks_exact(2) {
            self.current_mono_buf.push((pair[0] + pair[1]) * 0.5);
        }
        let max_len = sample_rate as usize * CURRENT_MONO_MAX_SECS;
        if self.current_mono_buf.len() > max_len {
            let drop_n = (sample_rate as usize * CURRENT_MONO_TRIM_SECS)
                .min(self.current_mono_buf.len() - max_len / 2);
            self.current_mono_buf.drain(..drop_n);
            self.current_mono_start_ms += drop_n as f64 * 1000.0 / sample_rate as f64;
        }

        if self.current_analysis_in_flight || self.transition_active {
            return;
        }
        let Some(track_id) = self.current_track_id() else {
            return;
        };
        let buffered_ms = self.current_mono_buf.len() as f64 * 1000.0 / sample_rate as f64;
        let min_initial_ms = if (5_000..=17_000).contains(&self.duration_ms) {
            (self.duration_ms - 1_500).max(3_500) as f64
        } else {
            14_000.0
        };
        let need_initial = !self.current_initial_analyzed && buffered_ms >= min_initial_ms;
        let need_tail = self.current_initial_analyzed
            && !self.current_tail_refreshed
            && self.duration_ms > 45_000
            && buffered_ms >= 12_000.0
            && self.current_decoded_pos_ms >= (self.duration_ms - 24_000) as f64;

        if need_initial || need_tail {
            let generation = self.analysis_gen.fetch_add(1, Ordering::AcqRel) + 1;
            self.current_analysis_in_flight = true;
            let _ = self.automix_tx.send(AutoMixJob::AnalyzeCurrent {
                generation,
                track_id,
                mono: self.current_mono_buf.clone(),
                sample_rate,
                window_start_ms: self.current_mono_start_ms,
                is_tail_refresh: need_tail,
                want_live_breeze: false,
            });
        }
    }

    fn decode_current_chunk(&mut self) -> (Result<DecodeStep, String>, u32) {
        self.decoded_buf.clear();
        if self.current_has_prefetched() {
            let sr = self.current_source_rate.max(1);
            let avail_samples = (self.current_prefetched.len() - self.current_prefetch_offset) & !1;
            let take = avail_samples.min(2048 * 2);
            self.decoded_buf.extend_from_slice(
                &self.current_prefetched
                    [self.current_prefetch_offset..self.current_prefetch_offset + take],
            );
            self.current_prefetch_offset += take;
            let frames = take / 2;
            let pos_ms = self.current_decoded_pos_ms.round() as i64;
            self.current_decoded_pos_ms += frames as f64 * 1000.0 / sr as f64;
            if !self.current_has_prefetched() {
                self.current_prefetched.clear();
                self.current_prefetched.shrink_to_fit();
                self.current_prefetch_offset = 0;
            }
            return (
                Ok(DecodeStep::Frames {
                    position_ms: pos_ms,
                }),
                sr,
            );
        }

        let Some(dec) = self.decoder.as_mut() else {
            return (Ok(DecodeStep::Eof), self.current_source_rate.max(1));
        };
        let res = dec.decode_next_stereo(&mut self.decoded_buf);
        let sr = dec.info.sample_rate.max(1);
        self.current_source_rate = sr;
        if let Ok(DecodeStep::Frames { position_ms }) = res {
            let frames = self.decoded_buf.len() / 2;
            let chunk_ms = frames as f64 * 1000.0 / sr as f64;
            // Prefer container PTS when it jumps by > 120 ms (e.g. VBR seek), otherwise integrate smoothly.
            if (position_ms as f64 - self.current_decoded_pos_ms).abs() > 120.0 && position_ms > 0 {
                self.current_decoded_pos_ms = position_ms as f64 + chunk_ms;
            } else {
                self.current_decoded_pos_ms += chunk_ms;
            }
        }
        (res, sr)
    }

    fn start_transition(&mut self, plan: TransitionPlan) {
        let out_sr = self.output_rate.max(1);
        let (next_track_id, next_title) = self
            .next_deck
            .as_ref()
            .and_then(|d| {
                self.queue
                    .get(d.index)
                    .map(|t| (t.id.clone(), t.title.clone()))
            })
            .unwrap_or_default();

        if let Some(next) = self.next_deck.as_mut() {
            let next_sr = next.sample_rate.max(1);
            let cue_in_frames =
                (plan.cue_in_ms * next_sr as f64 / 1000.0).round().max(0.0) as usize;
            let prefetched_frames = next.prefetched_pcm.len() / 2;
            if cue_in_frames < prefetched_frames {
                next.prefetch_offset = cue_in_frames * 2;
                next.source_cursor_frames = cue_in_frames as f64;
            } else {
                next.prefetched_pcm.clear();
                next.prefetch_offset = 0;
                next.vocals_pcm.clear();
                match next.decoder.seek_ms(plan.cue_in_ms.round() as i64) {
                    Ok(actual_ms) => {
                        next.source_cursor_frames = actual_ms as f64 * next_sr as f64 / 1000.0;
                    }
                    Err(err) => {
                        log::debug!(
                            "Next deck seek to cue-in failed ({err}); continuing sequentially"
                        );
                        next.source_cursor_frames = prefetched_frames as f64;
                    }
                }
            }
            next.eof = false;
            self.next_resampler.reconfigure(next_sr, out_sr);
            self.next_resampler.reset();
        }

        let use_wsola = (plan.initial_tempo_ratio - 1.0).abs() >= 0.0005;
        self.next_stretcher.reconfigure(out_sr);
        self.next_stretcher.reset();
        if use_wsola {
            self.next_stretcher.set_ratio(plan.initial_tempo_ratio);
        }
        self.dj_mixer.reconfigure(out_sr);
        self.dj_mixer.reset();
        self.next_linear_buf.clear();
        self.next_linear_offset = 0;

        self.transition_active = true;
        self.transition_use_wsola = use_wsola;
        self.transition_frames_done = 0;
        self.transition_frames_total =
            ((plan.duration_ms * out_sr as f64 / 1000.0).round() as usize).max(1);
        let ring_ms = self
            .output
            .as_ref()
            .map(|o| (o.ring().buffered_frames() * 1000) / out_sr as usize)
            .unwrap_or(0);
        self.transition_start_underruns = self
            .output
            .as_ref()
            .map(|o| o.ring().underrun_count())
            .unwrap_or(0);
        log::info!(
            "AutoMix start: style={:?} dur={:.0}ms cue_out={:.0}ms cue_in={:.0}ms bpm={:?}->{:?} ratio={:.4} wsola={} duck_out={} duck_in={} ring={}ms",
            plan.style,
            plan.duration_ms,
            plan.cue_out_ms,
            plan.cue_in_ms,
            self.current_analysis.bpm,
            self.next_deck.as_ref().and_then(|d| d.analysis.bpm),
            plan.initial_tempo_ratio,
            use_wsola,
            plan.duck_outgoing_vocals,
            plan.duck_incoming_vocals,
            ring_ms,
        );

        let info = TransitionInfo {
            duration_ms: plan.duration_ms.round().max(100.0) as u64,
            next_track_id,
            next_title,
            from_bpm: self.current_analysis.bpm,
            to_bpm: self.next_deck.as_ref().and_then(|d| d.analysis.bpm),
            from_key: self.current_analysis.key.map(|k| k.camelot_code()),
            to_key: self
                .next_deck
                .as_ref()
                .and_then(|d| d.analysis.key.map(|k| k.camelot_code())),
            harmonic_match: plan.harmonic_match.is_smooth(),
            beat_matched: plan.beat_matched,
            stem_assisted: plan.duck_outgoing_vocals || plan.duck_incoming_vocals,
            style: plan.style,
        };
        self.transition_plan = Some(plan);
        self.emit_event(EngineEvent::TransitionStarted(info));
    }

    fn pull_next_deck_output_frames(
        &mut self,
        needed_frames: usize,
        progress: f32,
        duck_incoming_vocals: bool,
    ) -> (usize, bool) {
        let out_sr = self.output_rate.max(1);
        let in_vocal_gain = if duck_incoming_vocals {
            incoming_vocal_gain_at(progress)
        } else {
            1.0
        };
        let vocal_attenuate = (1.0 - in_vocal_gain).max(0.0);

        let available = |s: &Self| -> usize {
            if s.transition_use_wsola {
                s.next_stretcher.available_frames()
            } else {
                s.next_linear_buf.len().saturating_sub(s.next_linear_offset) / 2
            }
        };

        while available(self) < needed_frames {
            self.next_decoded_buf.clear();
            let (got_frames, next_sr, reached_eof) = {
                let Some(next) = self.next_deck.as_mut() else {
                    break;
                };
                if next.eof {
                    (0, next.sample_rate.max(1), true)
                } else if next.prefetch_offset + 1 < next.prefetched_pcm.len() {
                    let sr = next.sample_rate.max(1);
                    let start = next.prefetch_offset;
                    let avail = (next.prefetched_pcm.len() - start) & !1;
                    let take = avail.min(2048 * 2);
                    self.next_decoded_buf
                        .extend_from_slice(&next.prefetched_pcm[start..start + take]);
                    if vocal_attenuate > 1e-4 && start < next.vocals_pcm.len() {
                        let v_len = next.vocals_pcm.len();
                        let v_end = v_len.min(start + take);
                        let tail_fade_samples = (sr as usize / 4) * 2; // 250 ms fade at vocals buffer end
                        let fade_start = v_len.saturating_sub(tail_fade_samples);
                        for k in 0..(v_end - start) {
                            let idx = start + k;
                            let mut att = vocal_attenuate;
                            if idx >= fade_start && tail_fade_samples > 0 {
                                let rem = (v_len - idx) as f32 / tail_fade_samples as f32;
                                att *= rem.clamp(0.0, 1.0);
                            }
                            self.next_decoded_buf[k] -= next.vocals_pcm[idx] * att;
                        }
                    }
                    next.prefetch_offset += take;
                    let frames = take / 2;
                    next.source_cursor_frames += frames as f64;
                    if next.prefetch_offset + 1 >= next.prefetched_pcm.len() {
                        next.prefetched_pcm.clear();
                        next.vocals_pcm.clear();
                        next.prefetch_offset = 0;
                    }
                    (frames, sr, false)
                } else {
                    let res = next.decoder.decode_next_stereo(&mut self.next_decoded_buf);
                    let sr = next.decoder.info.sample_rate.max(1);
                    next.sample_rate = sr;
                    match res {
                        Ok(DecodeStep::Frames { .. }) => {
                            let frames = self.next_decoded_buf.len() / 2;
                            next.source_cursor_frames += frames as f64;
                            (frames, sr, false)
                        }
                        Ok(DecodeStep::Eof) | Err(_) => {
                            next.eof = true;
                            (0, sr, true)
                        }
                    }
                }
            };

            if reached_eof {
                if self.transition_use_wsola {
                    self.next_stretcher.flush();
                }
                break;
            }
            if got_frames == 0 {
                continue;
            }

            self.next_resampler.reconfigure(next_sr, out_sr);
            self.next_resampled_buf.clear();
            self.next_resampler
                .process(&self.next_decoded_buf, &mut self.next_resampled_buf);
            if self.transition_use_wsola {
                self.next_stretcher.push_stereo(&self.next_resampled_buf);
            } else {
                self.next_linear_buf
                    .extend_from_slice(&self.next_resampled_buf);
            }
        }

        self.transition_next_buf.clear();
        let pulled = if self.transition_use_wsola {
            self.next_stretcher
                .pull_stereo(needed_frames, &mut self.transition_next_buf)
        } else {
            let avail = self
                .next_linear_buf
                .len()
                .saturating_sub(self.next_linear_offset)
                / 2;
            let take = needed_frames.min(avail);
            let samples = take * 2;
            self.transition_next_buf.extend_from_slice(
                &self.next_linear_buf[self.next_linear_offset..self.next_linear_offset + samples],
            );
            self.next_linear_offset += samples;
            if self.next_linear_offset >= self.next_linear_buf.len() {
                self.next_linear_buf.clear();
                self.next_linear_offset = 0;
            } else if self.next_linear_offset >= 65_536 {
                self.next_linear_buf.drain(..self.next_linear_offset);
                self.next_linear_offset = 0;
            }
            take
        };
        let next_eof = self.next_deck.as_ref().is_none_or(|d| d.eof);
        (pulled, next_eof)
    }

    /// Promotes the already-open next deck directly onto the live output ring without
    /// waiting for the ring to drain to zero (preventing inter-track underrun gaps) and
    /// preserving exact playback progress relative to the already-mixed portion.
    fn promote_next_decoder(&mut self) -> bool {
        let Some(next) = self.next_deck.take() else {
            return false;
        };
        let Some(track) = self.queue.get(next.index).cloned() else {
            self.cancel_transition_and_preload(true);
            return false;
        };
        if track.id != next.track_id {
            self.cancel_transition_and_preload(true);
            return false;
        }

        let was_active = self.transition_active;
        let used_wsola = self.transition_use_wsola;
        let out_sr = self.output_rate.max(1) as f64;
        let next_sr = next.sample_rate.max(1);

        // Preserve any unpushed overflow tail of the final crossfade chunk in `pending_out`,
        // then append the click-free continuation of the incoming deck right after it.
        if self.pending_offset > 0 {
            if self.pending_offset >= self.pending_out.len() {
                self.pending_out.clear();
            } else {
                self.pending_out.drain(..self.pending_offset);
            }
            self.pending_offset = 0;
        }
        if was_active {
            if used_wsola {
                self.next_stretcher.drain_to_raw(&mut self.pending_out);
            } else if self.next_linear_offset < self.next_linear_buf.len() {
                self.pending_out
                    .extend_from_slice(&self.next_linear_buf[self.next_linear_offset..]);
            }
        }
        self.next_stretcher.reset();
        self.next_linear_buf.clear();
        self.next_linear_offset = 0;
        self.dj_mixer.reset();

        self.current_index = Some(next.index);
        self.decoder = Some(next.decoder);
        self.current_prefetched = next.prefetched_pcm;
        self.current_prefetch_offset = next.prefetch_offset;
        self.current_source_rate = next_sr;
        self.current_decoded_pos_ms = next.source_cursor_frames * 1000.0 / next_sr as f64;
        self.eof_reached = next.eof && !self.current_has_prefetched();

        self.analysis_gen.fetch_add(1, Ordering::Release);
        self.current_analysis = next.analysis;
        self.current_mono_buf.clear();
        self.current_mono_start_ms = self.current_decoded_pos_ms;
        self.current_mono_rate = next_sr;
        self.current_initial_analyzed =
            self.current_analysis.bpm.is_some() || self.current_analysis.key.is_some();
        self.current_tail_refreshed = false;
        self.current_analysis_in_flight = false;

        self.transition_plan = None;
        self.transition_active = false;
        self.transition_use_wsola = false;
        self.transition_frames_done = 0;
        self.transition_frames_total = 0;
        self.preload_failed_for = None;

        self.duration_ms = if next.duration_ms > 0 {
            next.duration_ms
        } else {
            track.duration_ms
        };
        self.format_badge = if !next.format_badge.is_empty() {
            next.format_badge
        } else {
            guess_badge_from_track(&track)
        };

        self.stem_processor.set_automix_override(None);
        self.stem_processor.configure(next_sr);
        self.resampler.reconfigure(next_sr, self.output_rate);

        // Compute exact playback base offset: account for frames already buffered in `ring`
        // and `pending_out` that have not yet reached the speakers.
        let ring_buffered_frames = self
            .output
            .as_ref()
            .map(|o| o.ring().buffered_frames())
            .unwrap_or(0);
        let pending_frames = self.pending_out.len() / 2;
        let unplayed_ms = (ring_buffered_frames + pending_frames) as f64 * 1000.0 / out_sr;
        self.position_base_ms = (self.current_decoded_pos_ms - unplayed_ms).round() as i64;
        if let Some(out) = &self.output {
            out.ring().reset_consumed(0);
        }

        if was_active {
            let underruns = self
                .output
                .as_ref()
                .map(|o| {
                    o.ring()
                        .underrun_count()
                        .saturating_sub(self.transition_start_underruns)
                })
                .unwrap_or(0);
            log::info!(
                "AutoMix end: promoted={} pos_base={}ms underruns={}",
                track.title,
                self.position_base_ms,
                underruns
            );
            self.emit_event(EngineEvent::TransitionEnded);
        }
        self.seek_generation = self.seek_generation.wrapping_add(1);
        self.emit_event(EngineEvent::TrackChanged {
            track,
            auto_transition: true,
            automix: was_active,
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
        self.current_prefetched.clear();
        self.current_prefetch_offset = 0;
        self.cancel_transition_and_preload(true);
        self.reset_current_analysis();
        if let Some(cached) = self.analysis_cache.get(&track.id).cloned() {
            self.current_analysis = cached;
            self.current_initial_analyzed = true;
        }
        self.position_base_ms = start_pos_ms.max(0);
        self.current_decoded_pos_ms = start_pos_ms.max(0) as f64;
        self.duration_ms = track.duration_ms;
        self.format_badge = guess_badge_from_track(&track);
        if let Some(out) = &self.output {
            out.ring().set_playing(false);
            out.ring().clear();
            out.ring().reset_consumed(0);
        }
        self.seek_generation = self.seek_generation.wrapping_add(1);
        self.publish_snapshot();
        self.emit_event(EngineEvent::TrackChanged {
            track: track.clone(),
            auto_transition,
            automix: false,
        });
        self.emit_event(EngineEvent::PlaybackStateChanged {
            is_playing: false,
            is_buffering: true,
        });

        let input = match resolve_audio_input_for(
            &track,
            self.preferred_quality,
            self.qq_session.as_ref(),
            self.content_opener.as_ref(),
        ) {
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
                self.current_decoded_pos_ms = actual as f64;
            }
        }
        if decoder.info.duration_ms > 0 {
            self.duration_ms = decoder.info.duration_ms;
        }
        if !decoder.info.format_badge.is_empty() {
            self.format_badge = decoder.info.format_badge.clone();
        }
        self.current_source_rate = decoder.info.sample_rate.max(1);
        self.current_mono_rate = self.current_source_rate;
        self.current_mono_start_ms = self.current_decoded_pos_ms;
        self.stem_processor.configure(self.current_source_rate);
        self.resampler
            .reconfigure(self.current_source_rate, self.output_rate);

        self.decoder = Some(decoder);
        self.is_buffering = false;
        self.is_playing = auto_play;

        if let Some(out) = &self.output {
            out.ring().reset_consumed(0);
        }
        // Pre-fill ring buffer before enabling playback so opening a track never emits
        // an initial cold-start silence burst.
        if auto_play {
            self.pump_audio();
            if let Some(out) = &self.output {
                out.ensure_started();
                out.ring().set_playing(true);
            }
        }

        self.seek_generation = self.seek_generation.wrapping_add(1);
        self.publish_snapshot();
        self.emit_event(EngineEvent::PlaybackStateChanged {
            is_playing: self.is_playing,
            is_buffering: false,
        });
    }

    fn report_error(&mut self, err: String) {
        log::warn!("Playback error: {err}");
        self.is_buffering = false;
        self.is_playing = false;
        self.error_message = Some(err.clone());
        self.cancel_transition_and_preload(true);
        self.publish_snapshot();
        self.emit_event(EngineEvent::Error(err));
        self.emit_event(EngineEvent::PlaybackStateChanged {
            is_playing: false,
            is_buffering: false,
        });
    }

    fn emit_event(&self, evt: EngineEvent) {
        let _ = self.evt_tx.send(evt);
        self.wake_ui();
    }

    fn push_or_queue(
        ring: &crate::output::AudioRingBuffer,
        data: &[f32],
        pending_out: &mut Vec<f32>,
        pending_offset: &mut usize,
    ) -> bool {
        let written = ring.push_stereo(data);
        if written < data.len() {
            pending_out.clear();
            pending_out.extend_from_slice(&data[written..]);
            *pending_offset = 0;
            false
        } else {
            true
        }
    }

    fn pump_audio(&mut self) {
        self.maybe_schedule_preload();

        let Some(out) = &self.output else {
            return;
        };
        let ring = Arc::clone(out.ring());

        if self.pending_offset < self.pending_out.len() {
            let written = ring.push_stereo(&self.pending_out[self.pending_offset..]);
            self.pending_offset += written;
            if self.pending_offset < self.pending_out.len() {
                return;
            }
            self.pending_out.clear();
            self.pending_offset = 0;
        }

        // Keep ~330 ms buffered normally, expanding to ~650 ms right before and during
        // AutoMix transitions to absorb WSOLA/Breeze priming and OS scheduling jitter.
        let approaching_transition = self.transition_active
            || self
                .transition_plan
                .as_ref()
                .is_some_and(|p| self.current_decoded_pos_ms + 2_000.0 >= p.cue_out_ms);
        let target_frames = if approaching_transition {
            ((self.output_rate as usize * 650) / 1000).max(8192)
        } else {
            (self.output_rate as usize / 3).max(4096)
        };
        while ring.buffered_frames() < target_frames {
            if self.eof_reached {
                if self.next_deck.is_some() {
                    if self.promote_next_decoder() {
                        // Drain any appended transition continuation before decoding more.
                        if self.pending_offset < self.pending_out.len() {
                            let written =
                                ring.push_stereo(&self.pending_out[self.pending_offset..]);
                            self.pending_offset += written;
                            if self.pending_offset < self.pending_out.len() {
                                break;
                            }
                            self.pending_out.clear();
                            self.pending_offset = 0;
                        }
                        continue;
                    }
                }
                if ring.buffered_frames() == 0 && self.pending_offset >= self.pending_out.len() {
                    self.advance_track(true);
                }
                break;
            }

            let (decode_result, sr) = self.decode_current_chunk();
            match decode_result {
                Ok(DecodeStep::Frames { .. }) => {
                    if self.decoded_buf.is_empty() {
                        continue;
                    }
                    let decoded_copy = std::mem::take(&mut self.decoded_buf);
                    self.record_current_mono_and_maybe_analyze(&decoded_copy, sr);
                    self.decoded_buf = decoded_copy;
                    self.resampler.reconfigure(sr, self.output_rate);

                    // Update live outgoing Breeze vocal ducking before running stem separation.
                    if self.transition_active {
                        if let Some(plan) = &self.transition_plan {
                            if plan.duck_outgoing_vocals {
                                let p = (self.transition_frames_done as f32
                                    / self.transition_frames_total.max(1) as f32)
                                    .clamp(0.0, 1.0);
                                self.stem_processor
                                    .set_automix_override(Some((outgoing_vocal_gain_at(p), 1.0)));
                            }
                        }
                    }

                    self.stem_buf.clear();
                    self.stem_processor
                        .process_stereo(&self.decoded_buf, &mut self.stem_buf);
                    if self.stem_buf.is_empty() {
                        continue;
                    }
                    self.resampled_buf.clear();
                    self.resampler
                        .process(&self.stem_buf, &mut self.resampled_buf);

                    if self.seamless_transition
                        && !self.transition_active
                        && self.next_deck.is_some()
                    {
                        if let Some(plan) = self.transition_plan.clone() {
                            if self.current_decoded_pos_ms >= plan.cue_out_ms {
                                self.start_transition(plan);
                            }
                        }
                    }

                    if self.seamless_transition
                        && self.transition_active
                        && self.next_deck.is_some()
                    {
                        let Some(plan) = self.transition_plan.clone() else {
                            let ok = Self::push_or_queue(
                                &ring,
                                &self.resampled_buf,
                                &mut self.pending_out,
                                &mut self.pending_offset,
                            );
                            if !ok {
                                break;
                            }
                            continue;
                        };
                        let current_frames = self.resampled_buf.len() / 2;
                        let p = (self.transition_frames_done as f32
                            / self.transition_frames_total.max(1) as f32)
                            .clamp(0.0, 1.0);
                        if self.transition_use_wsola {
                            self.next_stretcher
                                .set_ratio(tempo_ratio_at_progress(plan.initial_tempo_ratio, p));
                        }

                        let (pulled, next_eof) = self.pull_next_deck_output_frames(
                            current_frames,
                            p,
                            plan.duck_incoming_vocals,
                        );
                        if pulled == current_frames {
                            self.dj_mixer.mix_block(
                                &self.resampled_buf,
                                &self.transition_next_buf,
                                self.transition_frames_done,
                                self.transition_frames_total,
                                &plan,
                                &mut self.mixed_buf,
                            );
                            self.transition_frames_done += current_frames;
                            let pushed_all = Self::push_or_queue(
                                &ring,
                                &self.mixed_buf,
                                &mut self.pending_out,
                                &mut self.pending_offset,
                            );
                            // Check completion *before* breaking on ring overflow so the final
                            // chunk always triggers immediate promotion without extra silence.
                            if self.transition_frames_done >= self.transition_frames_total
                                && self.promote_next_decoder()
                            {
                                if !pushed_all {
                                    break;
                                }
                                continue;
                            }
                            if !pushed_all {
                                break;
                            }
                        } else if next_eof {
                            // Incoming track is shorter than the planned crossfade; finish cleanly.
                            if pulled > 0 {
                                self.dj_mixer.mix_block(
                                    &self.resampled_buf[..pulled * 2],
                                    &self.transition_next_buf[..pulled * 2],
                                    self.transition_frames_done,
                                    self.transition_frames_total,
                                    &plan,
                                    &mut self.mixed_buf,
                                );
                                self.transition_frames_done += pulled;
                                let _ = Self::push_or_queue(
                                    &ring,
                                    &self.mixed_buf,
                                    &mut self.pending_out,
                                    &mut self.pending_offset,
                                );
                            }
                            if self.promote_next_decoder() {
                                continue;
                            }
                            break;
                        } else {
                            let ok = Self::push_or_queue(
                                &ring,
                                &self.resampled_buf,
                                &mut self.pending_out,
                                &mut self.pending_offset,
                            );
                            if !ok {
                                break;
                            }
                        }
                    } else {
                        let ok = Self::push_or_queue(
                            &ring,
                            &self.resampled_buf,
                            &mut self.pending_out,
                            &mut self.pending_offset,
                        );
                        if !ok {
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
                        if self.seamless_transition
                            && self.transition_active
                            && self.next_deck.is_some()
                        {
                            if let Some(plan) = self.transition_plan.clone() {
                                let rem_frames = self.resampled_buf.len() / 2;
                                let p = (self.transition_frames_done as f32
                                    / self.transition_frames_total.max(1) as f32)
                                    .clamp(0.0, 1.0);
                                let (pulled, _) = self.pull_next_deck_output_frames(
                                    rem_frames,
                                    p,
                                    plan.duck_incoming_vocals,
                                );
                                if pulled == rem_frames {
                                    self.dj_mixer.mix_block(
                                        &self.resampled_buf,
                                        &self.transition_next_buf,
                                        self.transition_frames_done,
                                        self.transition_frames_total,
                                        &plan,
                                        &mut self.mixed_buf,
                                    );
                                    self.transition_frames_done += rem_frames;
                                    let _ = Self::push_or_queue(
                                        &ring,
                                        &self.mixed_buf,
                                        &mut self.pending_out,
                                        &mut self.pending_offset,
                                    );
                                } else {
                                    let _ = Self::push_or_queue(
                                        &ring,
                                        &self.resampled_buf,
                                        &mut self.pending_out,
                                        &mut self.pending_offset,
                                    );
                                }
                            }
                        } else {
                            let _ = Self::push_or_queue(
                                &ring,
                                &self.resampled_buf,
                                &mut self.pending_out,
                                &mut self.pending_offset,
                            );
                        }
                    }
                    // Immediately promote the preloaded next deck if ready (keeping the ring
                    // filled with zero inter-track silence gap).
                    if self.next_deck.is_some() && self.promote_next_decoder() {
                        if self.pending_offset >= self.pending_out.len() {
                            continue;
                        }
                        break;
                    }
                    if ring.buffered_frames() == 0 && self.pending_offset >= self.pending_out.len()
                    {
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

fn run_automix_worker(
    loaders: AutoMixModelLoaders,
    rx: Receiver<AutoMixJob>,
    tx: Sender<AutoMixResult>,
    analysis_gen: Arc<AtomicU64>,
    preload_gen: Arc<AtomicU64>,
) {
    let mut analyzer = AutoMixAnalyzer::new(loaders);
    while let Ok(job) = rx.recv() {
        match job {
            AutoMixJob::AnalyzeCurrent {
                generation,
                track_id,
                mono,
                sample_rate,
                window_start_ms,
                is_tail_refresh,
                want_live_breeze,
            } => {
                if analysis_gen.load(Ordering::Acquire) != generation {
                    continue;
                }
                let mono_22k = resample_mono_sinc(&mono, sample_rate, ANALYSIS_SAMPLE_RATE);
                if analysis_gen.load(Ordering::Acquire) != generation {
                    continue;
                }
                let analysis = analyzer.analyze_mono_window(&mono_22k, window_start_ms);
                let live_breeze = if want_live_breeze {
                    analyzer.build_live_breeze_model()
                } else {
                    None
                };
                if analysis_gen.load(Ordering::Acquire) == generation {
                    let _ = tx.send(AutoMixResult::CurrentAnalyzed {
                        generation,
                        track_id,
                        analysis,
                        is_tail_refresh,
                        live_breeze,
                    });
                }
            }
            AutoMixJob::PrepareNext {
                generation,
                track_index,
                track,
                preferred_quality,
                qq_session,
                content_opener,
                want_live_breeze,
            } => {
                if preload_gen.load(Ordering::Acquire) != generation {
                    continue;
                }
                let input = match resolve_audio_input_for(
                    &track,
                    preferred_quality,
                    qq_session.as_ref(),
                    content_opener.as_ref(),
                ) {
                    Ok(inp) => inp,
                    Err(err) => {
                        log::debug!("AutoMix preload skipped for {}: {err}", track.id);
                        let _ = tx.send(AutoMixResult::NextPrepareFailed {
                            generation,
                            track_index,
                            track_id: track.id,
                        });
                        continue;
                    }
                };
                if preload_gen.load(Ordering::Acquire) != generation {
                    continue;
                }
                let mut decoder = match BusicDecoder::open(input) {
                    Ok(dec) => dec,
                    Err(err) => {
                        log::debug!("AutoMix preload open failed for {}: {err}", track.id);
                        let _ = tx.send(AutoMixResult::NextPrepareFailed {
                            generation,
                            track_index,
                            track_id: track.id,
                        });
                        continue;
                    }
                };

                let sr = decoder.info.sample_rate.max(1);
                let target_samples =
                    (sr as usize * 2 * MAX_PREFETCH_SECS).min(MAX_PREFETCH_STEREO_SAMPLES);
                let mut prefetched_pcm =
                    Vec::with_capacity(target_samples.min(sr as usize * 2 * 16));
                let mut aborted = false;
                while prefetched_pcm.len() < target_samples {
                    if preload_gen.load(Ordering::Acquire) != generation {
                        aborted = true;
                        break;
                    }
                    match decoder.decode_next_stereo(&mut prefetched_pcm) {
                        Ok(DecodeStep::Frames { .. }) => {}
                        Ok(DecodeStep::Eof) | Err(_) => break,
                    }
                }
                if aborted || preload_gen.load(Ordering::Acquire) != generation {
                    continue;
                }

                let sr = decoder.info.sample_rate.max(1);
                let duration_ms = if decoder.info.duration_ms > 0 {
                    decoder.info.duration_ms
                } else {
                    track.duration_ms
                };
                let format_badge = if !decoder.info.format_badge.is_empty() {
                    decoder.info.format_badge.clone()
                } else {
                    guess_badge_from_track(&track)
                };

                let result = analyzer.analyze_stereo_intro(&prefetched_pcm, sr, true);
                if preload_gen.load(Ordering::Acquire) != generation {
                    continue;
                }
                let live_breeze = if want_live_breeze && result.breeze_fast_for_live {
                    analyzer.build_live_breeze_model()
                } else {
                    None
                };
                let _ = tx.send(AutoMixResult::NextPrepared {
                    generation,
                    track_index,
                    track_id: track.id,
                    decoder,
                    sample_rate: sr,
                    duration_ms,
                    format_badge,
                    prefetched_pcm,
                    vocals_pcm: result.vocals_pcm,
                    analysis: result.analysis,
                    breeze_fast_for_live: result.breeze_fast_for_live,
                    live_breeze,
                });
            }
        }
    }
}

fn resolve_audio_input_for(
    track: &AudioTrack,
    preferred_quality: NeteaseQuality,
    qq_session: Option<&QqMusicSession>,
    content_opener: Option<&ContentOpener>,
) -> Result<AudioInput, String> {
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
        let resolved = NeteaseClient::global().resolve_song_url(song_id, Some(preferred_quality));
        let url = resolved
            .url
            .ok_or_else(|| "无法获取网易云音频播放地址（可能受版权或 VIP 限制）".to_string())?;
        let url_refresher: UrlRefresher = Arc::new(move || {
            let client = NeteaseClient::global();
            client.invalidate_song_url_cache(song_id);
            client
                .resolve_song_url(song_id, Some(preferred_quality))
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
        let url = qqmusic::resolve_song_url(uri, qq_session)?
            .ok_or_else(|| "无法获取 QQ 音乐播放地址（可能受版权或登录态限制）".to_string())?;
        let qq_uri = uri.to_string();
        let qq_sess = qq_session.cloned();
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
        if let Some(opener) = content_opener {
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

fn select_previous_index(queue_len: usize, current_index: Option<usize>) -> Option<usize> {
    if queue_len == 0 {
        return None;
    }
    let cur = current_index.unwrap_or(0).min(queue_len - 1);
    Some(if cur == 0 { queue_len - 1 } else { cur - 1 })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_track(id: &str) -> AudioTrack {
        AudioTrack {
            id: id.to_string(),
            title: format!("Track {id}"),
            artist: "Artist".to_string(),
            album: "Album".to_string(),
            uri: format!("file:///nonexistent_busic_test_{id}.mp3"),
            album_art_uri: None,
            duration_ms: 180_000,
            folder_name: String::new(),
            folder_path: String::new(),
            format_badge: "MP3".to_string(),
            is_lossless: false,
            is_hi_res: false,
            source: TrackSource::Local,
            source_id: None,
            netease_song_id: None,
            date_added_sec: 0,
            file_path: None,
        }
    }

    #[test]
    fn select_previous_index_handles_empty_middle_wrap_and_out_of_bounds() {
        assert_eq!(select_previous_index(0, None), None);
        assert_eq!(select_previous_index(0, Some(0)), None);
        assert_eq!(select_previous_index(1, Some(0)), Some(0));
        assert_eq!(select_previous_index(3, Some(2)), Some(1));
        assert_eq!(select_previous_index(3, Some(0)), Some(2));
        assert_eq!(select_previous_index(3, None), Some(2));
        assert_eq!(select_previous_index(3, Some(99)), Some(1));
    }

    #[test]
    fn skip_previous_always_switches_to_previous_track_past_three_seconds() {
        let (_cmd_tx, cmd_rx) = mpsc::channel();
        let (evt_tx, evt_rx) = mpsc::channel();
        let mut worker = AudioWorker::new(
            cmd_rx,
            evt_tx,
            Arc::new(RwLock::new(PlaybackSnapshot::default())),
            Arc::new(AtomicI64::new(0)),
            Arc::new(AtomicU64::new(0)),
            Arc::new(RwLock::new(None)),
            Arc::new(RwLock::new(None)),
            None,
            None,
            AutoMixModelLoaders::default(),
            NeteaseQuality::Standard,
        );

        // Empty queue is a safe no-op.
        worker.handle_command(EngineCommand::SkipPrevious);
        assert_eq!(worker.current_index, None);
        assert!(evt_rx.try_recv().is_err());

        worker.queue = vec![dummy_track("t0"), dummy_track("t1"), dummy_track("t2")];
        worker.current_index = Some(1);
        worker.duration_ms = 180_000;
        worker.position_base_ms = 60_000;
        worker.current_prefetched = vec![0.0; 16];
        worker.play_mode = PlayMode::Single;
        worker.is_playing = false;
        worker.transition_active = true;

        worker.handle_command(EngineCommand::SkipPrevious);
        assert_eq!(worker.current_index, Some(0));
        assert_eq!(worker.position_base_ms, 0);
        assert!(!worker.transition_active);
        let switched_ids: Vec<String> = evt_rx
            .try_iter()
            .filter_map(|e| match e {
                EngineEvent::TrackChanged {
                    track,
                    auto_transition: false,
                    automix: false,
                } => Some(track.id),
                _ => None,
            })
            .collect();
        assert_eq!(switched_ids, vec!["t0".to_string()]);

        // From index 0 past 3s, wraps straight to the last track instead of restarting track 0.
        worker.position_base_ms = 45_000;
        worker.current_prefetched = vec![0.0; 16];
        worker.handle_command(EngineCommand::SkipPrevious);
        assert_eq!(worker.current_index, Some(2));
        let wrapped_ids: Vec<String> = evt_rx
            .try_iter()
            .filter_map(|e| match e {
                EngineEvent::TrackChanged {
                    track,
                    auto_transition: false,
                    automix: false,
                } => Some(track.id),
                _ => None,
            })
            .collect();
        assert_eq!(wrapped_ids, vec!["t2".to_string()]);
    }

    #[test]
    fn seek_increments_seek_generation_and_notifies_snapshot_listener() {
        let (_cmd_tx, cmd_rx) = mpsc::channel();
        let (evt_tx, _evt_rx) = mpsc::channel();
        let observed = Arc::new(std::sync::Mutex::new(Vec::<(u64, u64, i64)>::new()));
        let observed_cb = Arc::clone(&observed);
        let listener: SnapshotListener = Arc::new(move |snap, ver| {
            if let Ok(mut guard) = observed_cb.lock() {
                guard.push((ver, snap.seek_generation, snap.position_ms));
            }
        });
        let wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let wakes_cb = Arc::clone(&wakes);
        let mut worker = AudioWorker::new(
            cmd_rx,
            evt_tx,
            Arc::new(RwLock::new(PlaybackSnapshot::default())),
            Arc::new(AtomicI64::new(0)),
            Arc::new(AtomicU64::new(0)),
            Arc::new(RwLock::new(Some(Arc::new(move || {
                wakes_cb.fetch_add(1, Ordering::SeqCst);
            })))),
            Arc::new(RwLock::new(Some(listener))),
            None,
            None,
            AutoMixModelLoaders::default(),
            NeteaseQuality::Standard,
        );
        worker.queue = vec![dummy_track("t0")];
        worker.current_index = Some(0);
        worker.duration_ms = 180_000;

        worker.handle_command(EngineCommand::SeekTo(75_000));
        worker.handle_command(EngineCommand::SeekTo(12_000));

        let log = observed.lock().unwrap().clone();
        assert_eq!(log, vec![(1, 1, 75_000), (2, 2, 12_000)]);
        assert_eq!(wakes.load(Ordering::SeqCst), 2);
    }
}
