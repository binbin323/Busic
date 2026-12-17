use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::{Duration, Instant};

use busic_core::model::{
    LyricAlignment, LyricBottomControlStyle, LyricFontSize, LyricLine, ParsedLyrics,
    find_active_line_index, format_duration_ms,
};
use egui::emath::TSTransform;
use egui::layers::ShapeIdx;
use egui::{
    Align, Align2, Color32, CornerRadius, Galley, Id, Layout, Margin, Pos2, Rect, RichText,
    ScrollArea, Sense, Shape, Stroke, Ui, pos2, vec2,
};

use crate::state::BusicState;
use crate::ui::components::{
    bold_label, connected_button_group, filled_pill_button, lerp_color, m3e_text_field,
    modal_bottom_sheet, paint_bold_text, paint_medium_text, toggle_switch, truncate_to_width,
};
use crate::ui::icons::{Icon, paint_icon};
use crate::ui::motion::{SpringSpec, animate_spring, smoothstep};
use crate::ui::shapes::{connected_segment_radius, paint_scallop, segmented_item_radius};
use crate::ui::theme::{
    BusicTheme, StageColors, font_bold, font_medium, font_regular, has_native_bold_cjk,
};

const LONG_PRESS_DURATION_S: f64 = 0.42;
const LONG_PRESS_MOVE_SLOP_DP: f32 = 14.0;
const MANUAL_SCROLL_RESUME_SECS: u64 = 3;
const MANUAL_SCROLL_RESUME_EXTRA_MS: u64 = 500;
const LYRICS_FOCAL_RATIO: f32 = 0.38;
const LYRICS_LINE_GAP: f32 = 18.0;
const LYRICS_SCROLL_STIFFNESS: f32 = 76.0;
const LYRICS_SCROLL_DAMPING: f32 = 0.96;
const LYRICS_REENTER_GAP_S: f64 = 0.25;
const LYRICS_PREWARM_BEFORE: usize = 6;
const LYRICS_PREWARM_AFTER: usize = 10;
const LYRICS_PREWARM_MAX_LINES_PER_FRAME: usize = 2;
const LYRICS_PREWARM_BUDGET: Duration = Duration::from_micros(2200);
const LYRICS_LAYOUT_MARGIN_PX: f32 = 140.0;

#[inline]
pub fn lyrics_progress_bar_rect_id() -> Id {
    Id::unique("m3e_lyrics_progress_exclude_rect")
}

#[derive(Debug, Clone, Copy)]
struct LyricLongPressState {
    line_idx: usize,
    start_time: f64,
    origin: Pos2,
    triggered: bool,
}

#[derive(Clone, Default)]
struct LyricClockState {
    track_id: String,
    smooth_ms: f64,
    last_time_s: f64,
    initialized: bool,
}

#[derive(Clone)]
struct LyricScrollSpring {
    track_id: String,
    offset_y: f32,
    velocity_y: f32,
    last_time_s: f64,
    initialized: bool,
    was_auto_scrolling: bool,
    last_observed_scroll_y: f32,
}

impl Default for LyricScrollSpring {
    fn default() -> Self {
        Self {
            track_id: String::new(),
            offset_y: 0.0,
            velocity_y: 0.0,
            last_time_s: 0.0,
            initialized: false,
            was_auto_scrolling: true,
            last_observed_scroll_y: 0.0,
        }
    }
}

#[derive(Clone, Default)]
struct LyricPointerTracker {
    press_origin: Option<Pos2>,
    in_viewport: bool,
    dragged_vertical: bool,
    last_scroll_y: f32,
    last_time_s: f64,
    initialized: bool,
}

#[derive(Clone, Default)]
struct LyricFocusWeights {
    track_id: String,
    weights: Vec<f32>,
    last_time_s: f64,
}

#[derive(Clone, Default, PartialEq, Eq)]
struct LyricsLayoutKey {
    track_id: String,
    line_count: usize,
    content_hash: u64,
    content_w_tenths: i32,
    main_pt_tenths: i32,
    sub_pt_tenths: i32,
    ppp_hundredths: i32,
    show_trans: bool,
    show_roma: bool,
    selection_mode: bool,
    karaoke: bool,
}

#[derive(Clone)]
struct CachedWordItem {
    galley: Arc<Galley>,
    width: f32,
    start_ms: i64,
    duration_ms: i64,
    is_ascii: bool,
}

#[derive(Clone)]
struct CachedWordRow {
    words: Vec<CachedWordItem>,
    total_width: f32,
}

#[derive(Clone)]
struct CachedLyricLine {
    main_galley: Arc<Galley>,
    main_height: f32,
    main_is_ascii: bool,
    /// Built lazily only for active/fading-out lines (`focus > 0.03`) or pre-warmed active lines.
    word_rows: Option<Vec<CachedWordRow>>,
    word_line_h: f32,
    bg_galley: Option<Arc<Galley>>,
    roma_galley: Option<Arc<Galley>>,
    trans_galley: Option<Arc<Galley>>,
}

#[derive(Clone)]
struct CachedLyricSlot {
    y_top: f32,
    block_height: f32,
    extra_h: f32,
    sel_pad_y: f32,
    line_pt: f32,
    laid_out: Option<CachedLyricLine>,
}

#[derive(Clone, Copy, Default)]
struct LyricsLayoutConfig {
    sub_pt: f32,
    content_w: f32,
    show_trans: bool,
    show_roma: bool,
    selection_mode: bool,
    karaoke: bool,
}

#[derive(Clone, Default)]
struct LyricsLayoutCache {
    key: LyricsLayoutKey,
    config: LyricsLayoutConfig,
    lines: Vec<CachedLyricSlot>,
    total_lines_height: f32,
    last_atlas_fill_ratio: f32,
}

#[inline]
fn lyrics_layout_cache_id() -> Id {
    Id::unique("busic_lyrics_layout_cache")
}

#[inline]
fn is_reentering_gap(last_time_s: f64, now_s: f64) -> bool {
    now_s < last_time_s || (now_s - last_time_s) > LYRICS_REENTER_GAP_S
}

fn estimate_wrapped_height(text: &str, pt: f32, content_w: f32, line_h_mult: f32) -> f32 {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return pt * line_h_mult;
    }
    let mut visual_units = 0.0f32;
    for ch in trimmed.chars() {
        if ch.is_ascii() {
            visual_units += if ch.is_ascii_whitespace() { 0.30 } else { 0.56 };
        } else {
            visual_units += 1.02;
        }
    }
    let usable_w = (content_w - 4.0).max(pt.max(1.0));
    let rows = (visual_units * pt / usable_w).ceil().max(1.0);
    rows * pt * line_h_mult
}

/// Returns line indices within `[center - before ..= center + after]` (clamped to `len`),
/// ordered outward from `center` so the active line and its immediate neighbors warm first.
fn outward_indices(len: usize, center: usize, before: usize, after: usize) -> Vec<usize> {
    if len == 0 {
        return Vec::new();
    }
    let c = center.min(len - 1);
    let lo = c.saturating_sub(before);
    let hi = (c + after).min(len - 1);
    let mut out = Vec::with_capacity(hi - lo + 1);
    out.push(c);
    let max_step = (c - lo).max(hi - c);
    for step in 1..=max_step {
        if let Some(next) = c.checked_add(step)
            && next <= hi
        {
            out.push(next);
        }
        if let Some(prev) = c.checked_sub(step)
            && prev >= lo
        {
            out.push(prev);
        }
    }
    out
}

fn compute_lyrics_content_hash(parsed: &ParsedLyrics) -> u64 {
    let mut h = DefaultHasher::new();
    parsed.lines.len().hash(&mut h);
    parsed.has_translation.hash(&mut h);
    parsed.has_romaji.hash(&mut h);
    parsed.has_word_timing.hash(&mut h);
    if let Some(first) = parsed.lines.first() {
        first.start_ms.hash(&mut h);
        first.text.hash(&mut h);
        first.translation.hash(&mut h);
        first.romaji.hash(&mut h);
        first.words.len().hash(&mut h);
    }
    if let Some(mid) = parsed.lines.get(parsed.lines.len() / 2) {
        mid.start_ms.hash(&mut h);
        mid.text.hash(&mut h);
    }
    if let Some(last) = parsed.lines.last() {
        last.start_ms.hash(&mut h);
        last.text.hash(&mut h);
        last.words.len().hash(&mut h);
    }
    h.finish()
}

fn build_lyrics_layout_skeleton(
    parsed: &ParsedLyrics,
    key: LyricsLayoutKey,
    main_pt: f32,
    config: LyricsLayoutConfig,
    atlas_fill_ratio: f32,
) -> LyricsLayoutCache {
    let sel_pad_y = if config.selection_mode { 8.0 } else { 4.0 };
    let active_pt = if config.selection_mode {
        (main_pt - 2.5).clamp(17.5, 22.0)
    } else {
        main_pt + 2.0
    };
    let bg_pt = (config.sub_pt - 1.0).max(11.0);
    let roma_pt = (config.sub_pt - 1.5).max(11.5);
    let trans_pt = config.sub_pt;

    let mut lines = Vec::with_capacity(parsed.lines.len());
    let mut cursor_y = 0.0f32;

    for (idx, line) in parsed.lines.iter().enumerate() {
        let line_pt = if !config.selection_mode && line.is_background {
            config.sub_pt
        } else {
            active_pt
        };
        let main_mult = if config.karaoke && !config.selection_mode && !line.words.is_empty() {
            1.32
        } else {
            1.28
        };
        let main_height = estimate_wrapped_height(&line.text, line_pt, config.content_w, main_mult);

        let mut sub_h = 0.0f32;
        if let Some(bg) = line.background_line.as_deref() {
            sub_h += estimate_wrapped_height(&bg.text, bg_pt, config.content_w, 1.28) + 4.0;
        }
        if config.show_roma
            && let Some(r) = line.romaji.as_deref().filter(|s| !s.trim().is_empty())
        {
            sub_h += estimate_wrapped_height(r, roma_pt, config.content_w, 1.28) + 4.0;
        }
        if config.show_trans
            && let Some(t) = line.translation.as_deref().filter(|s| !s.trim().is_empty())
        {
            sub_h += estimate_wrapped_height(t, trans_pt, config.content_w, 1.28) + 4.0;
        }
        let extra_h = if sub_h > 0.0 { sub_h + 2.0 } else { 0.0 };
        let block_height = (main_height + extra_h + sel_pad_y * 2.0 + 2.0).max(34.0);
        let y_top = cursor_y;
        cursor_y += block_height;
        if idx + 1 < parsed.lines.len() {
            cursor_y += LYRICS_LINE_GAP;
        }

        lines.push(CachedLyricSlot {
            y_top,
            block_height,
            extra_h,
            sel_pad_y,
            line_pt,
            laid_out: None,
        });
    }

    LyricsLayoutCache {
        key,
        config,
        lines,
        total_lines_height: cursor_y,
        last_atlas_fill_ratio: atlas_fill_ratio,
    }
}

impl LyricsLayoutCache {
    fn set_slot_height(&mut self, idx: usize, new_height: f32) -> f32 {
        let Some(slot) = self.lines.get_mut(idx) else {
            return 0.0;
        };
        let delta = new_height - slot.block_height;
        if delta.abs() <= 0.01 {
            return 0.0;
        }
        slot.block_height = new_height;
        for later in &mut self.lines[idx + 1..] {
            later.y_top += delta;
        }
        self.total_lines_height = (self.total_lines_height + delta).max(0.0);
        delta
    }

    fn ensure_line_laid_out(
        &mut self,
        fonts: &mut egui::epaint::FontsView<'_>,
        parsed: &ParsedLyrics,
        idx: usize,
    ) -> (bool, f32) {
        let (Some(slot), Some(line)) = (self.lines.get(idx), parsed.lines.get(idx)) else {
            return (false, 0.0);
        };
        if slot.laid_out.is_some() {
            return (false, 0.0);
        }
        let cfg = self.config;
        let line_pt = slot.line_pt;
        let sel_pad_y = slot.sel_pad_y;

        let main_font = font_bold(line_pt);
        let main_galley = fonts.layout(line.text.clone(), main_font, Color32::WHITE, cfg.content_w);
        let word_line_h = line_pt * 1.32;
        let mut main_height = main_galley.size().y;
        if cfg.karaoke && !cfg.selection_mode && !line.words.is_empty() {
            main_height = main_height.max(main_galley.rows.len().max(1) as f32 * word_line_h);
        }

        let mut sub_h = 0.0f32;
        let bg_galley = line.background_line.as_deref().map(|bg| {
            let g = fonts.layout(
                format!("({})", bg.text),
                font_regular((cfg.sub_pt - 1.0).max(11.0)),
                Color32::WHITE,
                cfg.content_w,
            );
            sub_h += g.size().y + 4.0;
            g
        });
        let roma_galley = if cfg.show_roma {
            line.romaji
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .map(|r| {
                    let g = fonts.layout(
                        r.to_string(),
                        font_regular((cfg.sub_pt - 1.5).max(11.5)),
                        Color32::WHITE,
                        cfg.content_w,
                    );
                    sub_h += g.size().y + 4.0;
                    g
                })
        } else {
            None
        };
        let trans_galley = if cfg.show_trans {
            line.translation
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .map(|t| {
                    let g = fonts.layout(
                        t.to_string(),
                        font_medium(cfg.sub_pt),
                        Color32::WHITE,
                        cfg.content_w,
                    );
                    sub_h += g.size().y + 4.0;
                    g
                })
        } else {
            None
        };

        let extra_h = if sub_h > 0.0 { sub_h + 2.0 } else { 0.0 };
        let block_height = (main_height + extra_h + sel_pad_y * 2.0 + 2.0).max(34.0);
        let word_rows = if cfg.karaoke && !cfg.selection_mode && !line.words.is_empty() {
            None
        } else {
            Some(Vec::new())
        };

        let slot = &mut self.lines[idx];
        slot.extra_h = extra_h;
        slot.laid_out = Some(CachedLyricLine {
            main_galley,
            main_height,
            main_is_ascii: line.text.is_ascii(),
            word_rows,
            word_line_h,
            bg_galley,
            roma_galley,
            trans_galley,
        });
        let delta = self.set_slot_height(idx, block_height);
        (true, delta)
    }

    fn ensure_word_rows(
        &mut self,
        fonts: &mut egui::epaint::FontsView<'_>,
        parsed: &ParsedLyrics,
        idx: usize,
    ) -> (bool, f32) {
        if !self.config.karaoke || self.config.selection_mode {
            return (false, 0.0);
        }
        let (line_worked, mut total_delta) = self.ensure_line_laid_out(fonts, parsed, idx);
        let (Some(slot), Some(line)) = (self.lines.get(idx), parsed.lines.get(idx)) else {
            return (line_worked, total_delta);
        };
        let Some(laid_out) = slot.laid_out.as_ref() else {
            return (line_worked, total_delta);
        };
        if laid_out.word_rows.is_some() {
            return (line_worked, total_delta);
        }
        let line_pt = slot.line_pt;
        let word_line_h = laid_out.word_line_h;
        let extra_h = slot.extra_h;
        let sel_pad_y = slot.sel_pad_y;
        let content_w = self.config.content_w;

        let main_font = font_bold(line_pt);
        let mut word_rows = Vec::new();
        let mut cur_row: Vec<CachedWordItem> = Vec::new();
        let mut row_w = 0.0f32;
        for word in &line.words {
            let g = fonts.layout_no_wrap(word.text.clone(), main_font.clone(), Color32::WHITE);
            let ww = g.size().x;
            if row_w > 0.0 && row_w + ww > content_w - 4.0 {
                word_rows.push(CachedWordRow {
                    words: std::mem::take(&mut cur_row),
                    total_width: row_w,
                });
                row_w = 0.0;
            }
            cur_row.push(CachedWordItem {
                galley: g,
                width: ww,
                start_ms: word.start_ms,
                duration_ms: word.duration_ms,
                is_ascii: word.text.is_ascii(),
            });
            row_w += ww;
        }
        if !cur_row.is_empty() {
            word_rows.push(CachedWordRow {
                words: cur_row,
                total_width: row_w,
            });
        }

        let new_block_h = if let Some(laid_out) = self.lines[idx].laid_out.as_mut() {
            laid_out.main_height = laid_out
                .main_height
                .max(word_rows.len() as f32 * word_line_h);
            laid_out.word_rows = Some(word_rows);
            (laid_out.main_height + extra_h + sel_pad_y * 2.0 + 2.0).max(34.0)
        } else {
            self.lines[idx].block_height
        };
        total_delta += self.set_slot_height(idx, new_block_h);
        (true, total_delta)
    }

    fn needs_word_rows(&self, idx: usize) -> bool {
        if !self.config.karaoke || self.config.selection_mode {
            return false;
        }
        self.lines
            .get(idx)
            .is_some_and(|s| s.laid_out.as_ref().is_none_or(|l| l.word_rows.is_none()))
    }
}

fn take_or_init_lyrics_cache(
    ctx: &egui::Context,
    state: &BusicState,
    track_id: &str,
    avail_w: f32,
) -> Option<Arc<LyricsLayoutCache>> {
    let parsed = state
        .current_lyrics
        .as_ref()
        .filter(|p| !p.is_pure_music && !state.lyrics_loading)?;
    let selection_mode = state.lyrics_selection_mode && !parsed.lines.is_empty();
    let main_pt = state.settings.lyrics_settings.font_size.main_pt();
    let sub_pt = state.settings.lyrics_settings.font_size.sub_pt();
    let karaoke = state.settings.lyrics_settings.enable_word_karaoke;
    let show_trans = state.lyrics_show_translation();
    let show_roma = state.lyrics_show_romaji();
    let sel_pad_x = if selection_mode { 10.0 } else { 4.0 };
    let checkbox_reserve = if selection_mode { 30.0 } else { 0.0 };
    let content_w = (avail_w.max(180.0) - sel_pad_x * 2.0 - checkbox_reserve).max(80.0);

    let desired_key = LyricsLayoutKey {
        track_id: track_id.to_string(),
        line_count: parsed.lines.len(),
        content_hash: compute_lyrics_content_hash(parsed),
        content_w_tenths: (content_w * 10.0).round() as i32,
        main_pt_tenths: (main_pt * 10.0).round() as i32,
        sub_pt_tenths: (sub_pt * 10.0).round() as i32,
        ppp_hundredths: (ctx.pixels_per_point() * 100.0).round() as i32,
        show_trans,
        show_roma,
        selection_mode,
        karaoke,
    };
    let config = LyricsLayoutConfig {
        sub_pt,
        content_w,
        show_trans,
        show_roma,
        selection_mode,
        karaoke,
    };

    let atlas_fill = ctx.fonts(|f| f.font_atlas_fill_ratio());
    let cache_id = lyrics_layout_cache_id();
    let existing = ctx.data_mut(|d| d.remove_temp::<Arc<LyricsLayoutCache>>(cache_id));
    if let Some(c) = existing
        && c.key == desired_key
        && atlas_fill + 1e-4 >= c.last_atlas_fill_ratio
    {
        return Some(c);
    }

    Some(Arc::new(build_lyrics_layout_skeleton(
        parsed,
        desired_key,
        main_pt,
        config,
        atlas_fill,
    )))
}

#[inline]
fn store_lyrics_cache(ctx: &egui::Context, cache: &Arc<LyricsLayoutCache>) {
    ctx.data_mut(|d| d.insert_temp(lyrics_layout_cache_id(), Arc::clone(cache)));
}

/// Incrementally pre-warms a window of lyric lines around the active line while settled on Cover
/// so transitioning into Lyrics avoids a mid-animation shaping/rasterization spike.
pub fn prewarm_lyrics_layout_cache(ctx: &egui::Context, state: &BusicState, avail_w: f32) {
    let Some(track) = state.playback.current_track.as_ref() else {
        return;
    };
    let Some(parsed) = state
        .current_lyrics
        .as_ref()
        .filter(|p| !p.is_pure_music && !state.lyrics_loading && !p.lines.is_empty())
    else {
        return;
    };
    let Some(mut cache_arc) = take_or_init_lyrics_cache(ctx, state, &track.id, avail_w) else {
        return;
    };

    let pos_ms = state.playback.position_ms + state.current_lyric_offset_ms();
    let raw_active = find_active_line_index(&parsed.lines, pos_ms);
    let center = if raw_active >= 0 {
        raw_active as usize
    } else {
        0
    };
    let order = outward_indices(
        parsed.lines.len(),
        center,
        LYRICS_PREWARM_BEFORE,
        LYRICS_PREWARM_AFTER,
    );
    let next_idx = (center + 1 < parsed.lines.len()).then_some(center + 1);
    let has_missing_lines = order
        .iter()
        .any(|&idx| cache_arc.lines[idx].laid_out.is_none());
    let has_missing_words =
        cache_arc.needs_word_rows(center) || next_idx.is_some_and(|n| cache_arc.needs_word_rows(n));

    let mut more_pending = false;
    if has_missing_lines || has_missing_words {
        let cache = Arc::make_mut(&mut cache_arc);
        let started = Instant::now();
        let mut work_done = 0usize;
        ctx.fonts_mut(|fonts| {
            for &idx in &order {
                if cache.lines[idx].laid_out.is_some() {
                    continue;
                }
                if work_done >= LYRICS_PREWARM_MAX_LINES_PER_FRAME
                    || (work_done >= 1 && started.elapsed() >= LYRICS_PREWARM_BUDGET)
                {
                    more_pending = true;
                    break;
                }
                let (worked, _) = cache.ensure_line_laid_out(fonts, parsed, idx);
                if worked {
                    work_done += 1;
                }
            }
            if !more_pending {
                for idx in [Some(center), next_idx].into_iter().flatten() {
                    if !cache.needs_word_rows(idx) {
                        continue;
                    }
                    if work_done >= 1 && started.elapsed() >= LYRICS_PREWARM_BUDGET {
                        more_pending = true;
                        break;
                    }
                    let (worked, _) = cache.ensure_word_rows(fonts, parsed, idx);
                    if worked {
                        work_done += 1;
                    }
                }
            }
            cache.last_atlas_fill_ratio = fonts.font_atlas_fill_ratio();
        });
    }

    store_lyrics_cache(ctx, &cache_arc);
    if more_pending {
        ctx.request_repaint_after(Duration::from_millis(16));
    }
}

/// Binary-searches the cached lyric blocks to find the visible index range `[start..end]`
/// overlapping `[vis_min_y, vis_max_y]` in O(log N) time so off-screen lines do zero work.
fn visible_line_range(lines: &[CachedLyricSlot], vis_min_y: f32, vis_max_y: f32) -> (usize, usize) {
    if lines.is_empty() {
        return (0, 0);
    }
    let start = lines.partition_point(|l| l.y_top + l.block_height < vis_min_y);
    let end = lines.partition_point(|l| l.y_top <= vis_max_y);
    (
        start.min(lines.len()),
        end.clamp(start.min(lines.len()), lines.len()),
    )
}

/// Binary-searches the cached lyric blocks to find the line closest to `target_y` in O(log N).
fn closest_line_index_at_y(lines: &[CachedLyricSlot], target_y: f32) -> Option<usize> {
    if lines.is_empty() {
        return None;
    }
    let idx = lines.partition_point(|l| l.y_top + l.block_height * 0.5 < target_y);
    if idx == 0 {
        Some(0)
    } else if idx >= lines.len() {
        Some(lines.len() - 1)
    } else {
        let prev = idx - 1;
        let d_prev = ((lines[prev].y_top + lines[prev].block_height * 0.5) - target_y).abs();
        let d_cur = ((lines[idx].y_top + lines[idx].block_height * 0.5) - target_y).abs();
        Some(if d_prev <= d_cur { prev } else { idx })
    }
}

/// Advances the smooth 60–120fps interpolated lyrics clock, softly phase-locked to the audio
/// engine's live atomic playback position so karaoke sweeps never stair-step.
fn step_smooth_lyric_clock(
    clock: &mut LyricClockState,
    track_id: &str,
    raw_ms: i64,
    is_playing: bool,
    now_s: f64,
) -> i64 {
    if !clock.initialized || clock.track_id != track_id {
        clock.track_id = track_id.to_string();
        clock.smooth_ms = raw_ms as f64;
        clock.last_time_s = now_s;
        clock.initialized = true;
        return raw_ms;
    }
    let dt = (now_s - clock.last_time_s).clamp(0.0, 0.08);
    clock.last_time_s = now_s;
    if !is_playing {
        clock.smooth_ms = raw_ms as f64;
        return raw_ms;
    }
    clock.smooth_ms += dt * 1000.0;
    let err = raw_ms as f64 - clock.smooth_ms;
    if err.abs() > 140.0 {
        clock.smooth_ms = raw_ms as f64;
    } else {
        let pull = 1.0 - (-14.0 * dt).exp();
        clock.smooth_ms += err * pull;
    }
    clock.smooth_ms.round().max(0.0) as i64
}

/// Integrates one frame of the critically-damped lyrics auto-scroll spring.
fn step_lyric_scroll_spring(spring: &mut LyricScrollSpring, target_y: f32, now_s: f64) -> bool {
    let dt = ((now_s - spring.last_time_s) as f32).clamp(0.0, 0.05);
    spring.last_time_s = now_s;
    if dt <= 0.0 {
        return (spring.offset_y - target_y).abs() > 0.35 || spring.velocity_y.abs() > 1.0;
    }
    let sub_steps = if dt > 0.018 { 2 } else { 1 };
    let h = dt / sub_steps as f32;
    let omega = LYRICS_SCROLL_STIFFNESS.sqrt();
    let c = 2.0 * LYRICS_SCROLL_DAMPING * omega;
    for _ in 0..sub_steps {
        let disp = spring.offset_y - target_y;
        let accel = -LYRICS_SCROLL_STIFFNESS * disp - c * spring.velocity_y;
        spring.velocity_y += accel * h;
        spring.offset_y += spring.velocity_y * h;
    }
    if (spring.offset_y - target_y).abs() < 0.35 && spring.velocity_y.abs() < 2.0 {
        spring.offset_y = target_y;
        spring.velocity_y = 0.0;
        false
    } else {
        true
    }
}

pub fn show_lyrics_stage(ui: &mut Ui, state: &mut BusicState, theme: &BusicTheme) {
    let ctx = ui.ctx().clone();
    let sc = theme.stage_colors();
    let now_s = ctx.input(|i| i.time);
    let time_s = now_s as f32;
    let avail_w = ui.available_width().max(180.0);
    ui.spacing_mut().item_spacing.y = 0.0;

    let track_id = state
        .playback
        .current_track
        .as_ref()
        .map(|t| t.id.clone())
        .unwrap_or_default();

    // Ensure selection mode never persists when current lyrics are missing or instrumental
    let total_lines = state
        .current_lyrics
        .as_ref()
        .filter(|l| !l.is_pure_music)
        .map(|l| l.lines.len())
        .unwrap_or(0);
    if state.lyrics_selection_mode && total_lines == 0 {
        state.clear_lyrics_selection();
    }

    let selection_mode = state.lyrics_selection_mode;
    let show_bottom_controls =
        state.settings.lyrics_settings.bottom_control_style == LyricBottomControlStyle::Full;
    let footer_h = if selection_mode {
        104.0
    } else if show_bottom_controls {
        136.0
    } else {
        48.0
    };
    let scroll_h = (ui.available_height() - footer_h).max(160.0);
    let scroll_vp_rect = Rect::from_min_size(ui.cursor().min, vec2(avail_w, scroll_h));

    // Ignore pointer interactions behind open modal sheets or the More menu
    let modal_blocking = state.show_now_playing_menu
        || state.show_queue_sheet
        || state.show_sleep_timer_sheet
        || state.show_stem_mixer_sheet
        || state.show_lyrics_settings_sheet
        || state.show_lyrics_search_sheet
        || state.add_to_playlist_target.is_some();

    // Read pointer inputs once for conflict-free manual scroll + long-press arbitration
    let (primary_down, primary_pressed, interact_pos, wheel_y) = if modal_blocking {
        (false, false, None, 0.0)
    } else {
        ctx.input(|i| {
            (
                i.pointer.primary_down(),
                i.pointer.primary_pressed(),
                i.pointer.interact_pos(),
                i.smooth_scroll_delta.y,
            )
        })
    };

    // Track long-press across frames (works both while playing and while paused)
    let lp_id = Id::unique("busic_lyric_long_press");
    let mut lp_state = ctx.data(|d| d.get_temp::<Option<LyricLongPressState>>(lp_id).flatten());
    let mut suppress_click_line: Option<usize> = None;
    let mut lp_needs_repaint = false;
    let mut lp_poll_20ms = false;

    if !primary_down {
        if let Some(lp) = lp_state.take() {
            if lp.triggered {
                suppress_click_line = Some(lp.line_idx);
            }
        }
    } else if let Some(mut lp) = lp_state {
        if interact_pos.is_some_and(|p| p.distance(lp.origin) > LONG_PRESS_MOVE_SLOP_DP) {
            lp_state = None;
        } else if !lp.triggered {
            if now_s - lp.start_time >= LONG_PRESS_DURATION_S {
                lp.triggered = true;
                if total_lines > 0 && lp.line_idx < total_lines {
                    state.lyrics_selection_mode = true;
                    state.lyrics_selected_indices.insert(lp.line_idx);
                    state.lyrics_auto_scroll = false;
                    state.lyrics_last_manual_scroll = None;
                }
                lp_state = Some(lp);
                lp_needs_repaint = true;
            } else {
                lp_state = Some(lp);
                lp_poll_20ms = true;
            }
        }
    }
    if lp_needs_repaint {
        ctx.request_repaint();
    } else if lp_poll_20ms {
        ctx.request_repaint_after(Duration::from_millis(16));
    }

    // Track pointer drag inside lyrics viewport BEFORE ScrollArea runs so slow drags never fight auto-scroll
    let ptr_id = Id::unique("busic_lyric_ptr_tracker");
    let mut ptr_tracker = ctx.data(|d| {
        d.get_temp::<LyricPointerTracker>(ptr_id)
            .unwrap_or_default()
    });
    if ptr_tracker.initialized && is_reentering_gap(ptr_tracker.last_time_s, now_s) {
        ptr_tracker.press_origin = None;
        ptr_tracker.in_viewport = false;
        ptr_tracker.dragged_vertical = false;
    }
    ptr_tracker.last_time_s = now_s;
    ptr_tracker.initialized = true;
    if primary_pressed {
        let in_vp = interact_pos.is_some_and(|p| scroll_vp_rect.contains(p));
        ptr_tracker.press_origin = interact_pos;
        ptr_tracker.in_viewport = in_vp;
        ptr_tracker.dragged_vertical = false;
    } else if primary_down && ptr_tracker.in_viewport {
        if let (Some(orig), Some(cur)) = (ptr_tracker.press_origin, interact_pos) {
            if (cur.y - orig.y).abs() >= 6.0 {
                ptr_tracker.dragged_vertical = true;
            }
        }
    } else if !primary_down {
        ptr_tracker.in_viewport = false;
        ptr_tracker.press_origin = None;
    }

    let user_dragging_lyrics = !selection_mode
        && ((primary_down && ptr_tracker.in_viewport && ptr_tracker.dragged_vertical)
            || (wheel_y.abs() > 0.5 && interact_pos.is_some_and(|p| scroll_vp_rect.contains(p))));
    if user_dragging_lyrics {
        state.lyrics_auto_scroll = false;
        state.lyrics_last_manual_scroll = Some(Instant::now());
        lp_state = None;
    }

    // Auto-resume smooth scrolling 3.5s after user finishes scrolling & coasting
    let resume_timeout = Duration::from_secs(MANUAL_SCROLL_RESUME_SECS)
        + Duration::from_millis(MANUAL_SCROLL_RESUME_EXTRA_MS);
    if !selection_mode
        && !state.lyrics_auto_scroll
        && !(primary_down && ptr_tracker.in_viewport)
        && let Some(last) = state.lyrics_last_manual_scroll
    {
        if last.elapsed() >= resume_timeout {
            state.lyrics_auto_scroll = true;
            state.lyrics_last_manual_scroll = None;
        } else {
            ctx.request_repaint_after(Duration::from_millis(80));
        }
    }

    // Compute smooth 60–120fps lyrics clock (or live-preview timestamp while scrubbing progress bar)
    let offset_ms = state.current_lyric_offset_ms();
    let scrubbing_bar = state.seek_drag_ms.is_some();
    let raw_playback_ms = state.seek_drag_ms.unwrap_or(state.playback.position_ms);
    let clock_id = Id::unique("busic_lyric_smooth_clock");
    let smooth_playback_ms = if scrubbing_bar {
        ctx.data_mut(|d| {
            d.insert_temp(
                clock_id,
                LyricClockState {
                    track_id: track_id.clone(),
                    smooth_ms: raw_playback_ms as f64,
                    last_time_s: now_s,
                    initialized: true,
                },
            );
        });
        raw_playback_ms
    } else {
        ctx.data_mut(|d| {
            let mut clk = d.get_temp::<LyricClockState>(clock_id).unwrap_or_default();
            let ms = step_smooth_lyric_clock(
                &mut clk,
                &track_id,
                raw_playback_ms,
                state.playback.is_playing,
                now_s,
            );
            d.insert_temp(clock_id, clk);
            ms
        })
    };
    let pos_ms = smooth_playback_ms + offset_ms;

    let centered = state.settings.lyrics_settings.alignment == LyricAlignment::Center;
    let karaoke = state.settings.lyrics_settings.enable_word_karaoke;
    let show_trans = state.lyrics_show_translation();
    let show_roma = state.lyrics_show_romaji();
    let page_transitioning = ui.painter().opacity() < 0.985;

    let mut seek_request: Option<(i64, bool)> = None;
    let mut toggle_select_idx: Option<usize> = None;
    let mut started_long_press: Option<LyricLongPressState> = None;
    let mut preview_target: Option<(usize, i64)> = None;

    // Consistent top/bottom padding across Normal & Selection mode so long-pressing NEVER jumps!
    let top_pad = scroll_h * 0.34;
    let bottom_pad = scroll_h * 0.56;

    // Resolve incremental layout cache BEFORE ScrollArea and lay out only the visible viewport
    // (plus lazy karaoke word rows for focused lines only), preventing mid-transition frame spikes.
    let scroll_spring_id = Id::unique("busic_lyric_scroll_spring");
    let focus_id = Id::unique("busic_lyric_focus_weights");
    let scroll_id = ui.make_persistent_id(("busic_lyrics_scroll", &track_id));
    let stored_scroll_y = egui::scroll_area::State::load(&ctx, scroll_id)
        .map(|s| s.clamped_offset().y)
        .unwrap_or(ptr_tracker.last_scroll_y);

    let mut layout_cache: Option<Arc<LyricsLayoutCache>> = None;
    let mut driven_scroll_y: Option<f32> = None;
    let mut manual_scroll_override: Option<f32> = None;
    let mut scroll_spring_moving = false;
    let mut focus_animating = false;
    let mut focus_weights: Vec<f32> = Vec::new();
    let mut active_idx_for_frame: Option<usize> = None;
    let mut lines_start_y = top_pad;
    let mut show_intro_dots = false;
    let mut intro_frac = 0.0f32;
    let mut prewarm_more_pending = false;

    if let (Some(parsed), Some(mut cache_arc)) = (
        state.current_lyrics.as_ref(),
        take_or_init_lyrics_cache(&ctx, state, &track_id, avail_w),
    ) {
        let raw_active = find_active_line_index(&parsed.lines, pos_ms);
        let active_idx = if raw_active >= 0 {
            Some(raw_active as usize)
        } else {
            None
        };
        active_idx_for_frame = active_idx;

        if !selection_mode
            && active_idx.is_none()
            && let Some(first) = parsed.lines.first()
            && first.start_ms > 2200
            && pos_ms < first.start_ms
        {
            show_intro_dots = true;
            intro_frac = (pos_ms.max(0) as f32 / first.start_ms.max(1) as f32).clamp(0.0, 1.0);
            lines_start_y = top_pad + 30.0;
        }

        let n = cache_arc.lines.len();
        let (weights, f_anim) = ctx.data_mut(|d| {
            let mut fw = d
                .get_temp::<LyricFocusWeights>(focus_id)
                .unwrap_or_default();
            let reset_focus = fw.track_id != track_id
                || fw.weights.len() != n
                || is_reentering_gap(fw.last_time_s, now_s);
            if reset_focus {
                fw.track_id = track_id.clone();
                fw.weights.clear();
                fw.weights.resize(n, 0.0);
                if let Some(aidx) = active_idx
                    && aidx < n
                    && !selection_mode
                {
                    fw.weights[aidx] = 1.0;
                }
                fw.last_time_s = now_s;
                let out = fw.weights.clone();
                d.insert_temp(focus_id, fw);
                return (out, false);
            }
            let dt = ((now_s - fw.last_time_s) as f32).clamp(0.0, 0.05);
            fw.last_time_s = now_s;
            let k = 1.0 - (-12.5 * dt).exp();
            let mut any_moving = false;
            for (i, w) in fw.weights.iter_mut().enumerate() {
                let target = if !selection_mode && active_idx == Some(i) {
                    1.0
                } else {
                    0.0
                };
                let diff = target - *w;
                if diff.abs() > 0.003 {
                    *w = (*w + diff * k).clamp(0.0, 1.0);
                    any_moving = true;
                } else {
                    *w = target;
                }
            }
            let out = fw.weights.clone();
            d.insert_temp(focus_id, fw);
            (out, any_moving)
        });
        focus_weights = weights;
        focus_animating = f_anim;

        let credits_h = if !selection_mode && !parsed.credits.is_empty() {
            14.0 + parsed.credits.len() as f32 * 18.0
        } else {
            0.0
        };
        let finger_on_lyrics = !selection_mode && primary_down && ptr_tracker.in_viewport;
        let holding_line = lp_state.is_some();
        let auto_drive = (state.lyrics_auto_scroll || scrubbing_bar)
            && !selection_mode
            && !user_dragging_lyrics
            && !holding_line
            && !finger_on_lyrics;

        let compute_target_and_max = |c: &LyricsLayoutCache| -> (f32, f32) {
            let total_content_h = lines_start_y + c.total_lines_height + credits_h + bottom_pad;
            let max_y = (total_content_h - scroll_h).max(0.0);
            let target_y = if let Some(aidx) = active_idx
                && let Some(cl) = c.lines.get(aidx)
            {
                let center_y = lines_start_y + cl.y_top + cl.block_height * 0.5;
                (center_y - scroll_h * LYRICS_FOCAL_RATIO).clamp(0.0, max_y)
            } else {
                0.0
            };
            (target_y, max_y)
        };

        let mut sp = ctx.data(|d| {
            d.get_temp::<LyricScrollSpring>(scroll_spring_id)
                .unwrap_or_default()
        });
        let spring_reentering = sp.initialized && is_reentering_gap(sp.last_time_s, now_s);
        let snap_spring = !sp.initialized || sp.track_id != track_id || spring_reentering;

        let (initial_target_y, _) = compute_target_and_max(&cache_arc);
        let mut est_scroll_y = if auto_drive {
            if snap_spring {
                initial_target_y
            } else if !sp.was_auto_scrolling {
                sp.last_observed_scroll_y
            } else {
                sp.offset_y
            }
        } else {
            stored_scroll_y
        };
        let (init_vis_start, _) = visible_line_range(
            &cache_arc.lines,
            (est_scroll_y - lines_start_y) - LYRICS_LAYOUT_MARGIN_PX,
            (est_scroll_y + scroll_h - lines_start_y) + LYRICS_LAYOUT_MARGIN_PX,
        );
        let anchor_idx = if auto_drive {
            active_idx.unwrap_or(init_vis_start)
        } else {
            init_vis_start
        };

        let mut total_above_delta = 0.0f32;
        {
            let cache = Arc::make_mut(&mut cache_arc);
            let mut needs_fonts = false;
            let (check_start, check_end) = visible_line_range(
                &cache.lines,
                (est_scroll_y - lines_start_y) - LYRICS_LAYOUT_MARGIN_PX,
                (est_scroll_y + scroll_h - lines_start_y) + LYRICS_LAYOUT_MARGIN_PX,
            );
            for idx in check_start..check_end {
                if cache.lines[idx].laid_out.is_none()
                    || (focus_weights.get(idx).copied().unwrap_or(0.0) > 0.03
                        && cache.needs_word_rows(idx))
                {
                    needs_fonts = true;
                    break;
                }
            }
            if !needs_fonts
                && auto_drive
                && let Some(aidx) = active_idx
                && let Some(slot) = cache.lines.get(aidx)
            {
                needs_fonts = slot.laid_out.is_none()
                    || (focus_weights.get(aidx).copied().unwrap_or(0.0) > 0.03
                        && cache.needs_word_rows(aidx));
            }
            let prewarm_order = if !page_transitioning {
                if auto_drive {
                    outward_indices(n, active_idx.unwrap_or(check_start), 4, 10)
                } else {
                    (check_end..(check_end + 6).min(n)).collect()
                }
            } else {
                Vec::new()
            };
            let next_active = active_idx.and_then(|a| (a + 1 < n).then_some(a + 1));
            if !needs_fonts && !page_transitioning {
                needs_fonts = prewarm_order
                    .iter()
                    .any(|&idx| cache.lines[idx].laid_out.is_none())
                    || (auto_drive && next_active.is_some_and(|na| cache.needs_word_rows(na)));
            }

            if needs_fonts {
                ctx.fonts_mut(|fonts| {
                    for _ in 0..2 {
                        let (vs, ve) = visible_line_range(
                            &cache.lines,
                            (est_scroll_y - lines_start_y) - LYRICS_LAYOUT_MARGIN_PX,
                            (est_scroll_y + scroll_h - lines_start_y) + LYRICS_LAYOUT_MARGIN_PX,
                        );
                        let mut pass_changed = false;
                        let mut pass_above_delta = 0.0f32;
                        for idx in vs..ve {
                            let (worked, d) = cache.ensure_line_laid_out(fonts, parsed, idx);
                            if worked {
                                pass_changed = true;
                            }
                            if d != 0.0 && idx < anchor_idx {
                                pass_above_delta += d;
                            }
                            if focus_weights.get(idx).copied().unwrap_or(0.0) > 0.03 {
                                let (w_worked, wd) = cache.ensure_word_rows(fonts, parsed, idx);
                                if w_worked {
                                    pass_changed = true;
                                }
                                if wd != 0.0 && idx < anchor_idx {
                                    pass_above_delta += wd;
                                }
                            }
                        }
                        if auto_drive
                            && let Some(aidx) = active_idx
                            && aidx < n
                        {
                            let (worked, _) = cache.ensure_line_laid_out(fonts, parsed, aidx);
                            if worked {
                                pass_changed = true;
                            }
                            if focus_weights.get(aidx).copied().unwrap_or(0.0) > 0.03 {
                                let (w_worked, _) = cache.ensure_word_rows(fonts, parsed, aidx);
                                if w_worked {
                                    pass_changed = true;
                                }
                            }
                        }
                        if pass_above_delta != 0.0 {
                            est_scroll_y = (est_scroll_y + pass_above_delta).max(0.0);
                            total_above_delta += pass_above_delta;
                        }
                        if !pass_changed {
                            break;
                        }
                    }

                    if !page_transitioning {
                        let started = Instant::now();
                        let mut work_done = 0usize;
                        for &idx in &prewarm_order {
                            if cache.lines[idx].laid_out.is_some() {
                                continue;
                            }
                            if work_done >= LYRICS_PREWARM_MAX_LINES_PER_FRAME
                                || (work_done >= 1 && started.elapsed() >= LYRICS_PREWARM_BUDGET)
                            {
                                prewarm_more_pending = true;
                                break;
                            }
                            let (worked, d) = cache.ensure_line_laid_out(fonts, parsed, idx);
                            if d != 0.0 && idx < anchor_idx {
                                total_above_delta += d;
                            }
                            if worked {
                                work_done += 1;
                            }
                        }
                        if !prewarm_more_pending
                            && auto_drive
                            && let Some(na) = next_active
                            && cache.needs_word_rows(na)
                        {
                            if work_done >= 1 && started.elapsed() >= LYRICS_PREWARM_BUDGET {
                                prewarm_more_pending = true;
                            } else {
                                let (_, d) = cache.ensure_word_rows(fonts, parsed, na);
                                if d != 0.0 && na < anchor_idx {
                                    total_above_delta += d;
                                }
                            }
                        }
                    }

                    cache.last_atlas_fill_ratio = fonts.font_atlas_fill_ratio();
                });
            }
        }

        let (target_scroll_y, max_scroll_y) = compute_target_and_max(&cache_arc);
        if total_above_delta.abs() > 0.01 {
            ptr_tracker.last_scroll_y =
                (ptr_tracker.last_scroll_y + total_above_delta).clamp(0.0, max_scroll_y);
            if !snap_spring {
                sp.offset_y = (sp.offset_y + total_above_delta).clamp(0.0, max_scroll_y);
                sp.last_observed_scroll_y =
                    (sp.last_observed_scroll_y + total_above_delta).clamp(0.0, max_scroll_y);
            }
            if !auto_drive {
                manual_scroll_override =
                    Some((stored_scroll_y + total_above_delta).clamp(0.0, max_scroll_y));
            }
        }

        let (offset_opt, moving) = if snap_spring && auto_drive {
            sp.track_id = track_id.clone();
            sp.offset_y = target_scroll_y;
            sp.velocity_y = 0.0;
            sp.last_time_s = now_s;
            sp.initialized = true;
            sp.was_auto_scrolling = true;
            sp.last_observed_scroll_y = target_scroll_y;
            (Some(sp.offset_y), false)
        } else if !sp.initialized || sp.track_id != track_id {
            sp.track_id = track_id.clone();
            sp.offset_y = target_scroll_y;
            sp.velocity_y = 0.0;
            sp.last_time_s = now_s;
            sp.initialized = true;
            sp.was_auto_scrolling = false;
            sp.last_observed_scroll_y = stored_scroll_y.clamp(0.0, max_scroll_y);
            (None, false)
        } else if auto_drive {
            if !sp.was_auto_scrolling {
                // Seed spring smoothly from actual manual scroll offset (zero teleport!)
                sp.offset_y = sp.last_observed_scroll_y.clamp(0.0, max_scroll_y);
                sp.velocity_y = 0.0;
                sp.last_time_s = now_s;
            }
            let still_moving = step_lyric_scroll_spring(&mut sp, target_scroll_y, now_s);
            sp.offset_y = sp.offset_y.clamp(0.0, max_scroll_y);
            sp.was_auto_scrolling = true;
            (Some(sp.offset_y), still_moving)
        } else {
            sp.was_auto_scrolling = false;
            sp.velocity_y = 0.0;
            sp.last_time_s = now_s;
            (None, false)
        };
        ctx.data_mut(|d| d.insert_temp(scroll_spring_id, sp));
        store_lyrics_cache(&ctx, &cache_arc);
        layout_cache = Some(cache_arc);
        driven_scroll_y = offset_opt;
        scroll_spring_moving = moving;
    }

    // Determine the manual-scroll center preview line in O(log N) BEFORE painting so it highlights crisply
    let current_scroll_est = driven_scroll_y.unwrap_or(ptr_tracker.last_scroll_y);
    let preview_idx: Option<usize> = if !selection_mode
        && !state.lyrics_auto_scroll
        && !scrubbing_bar
        && let (Some(parsed), Some(cache)) = (state.current_lyrics.as_ref(), layout_cache.as_ref())
    {
        let center_in_lines = current_scroll_est + scroll_h * 0.5 - lines_start_y;
        let idx = closest_line_index_at_y(&cache.lines, center_in_lines);
        if let Some(i) = idx
            && let Some(line) = parsed.lines.get(i)
        {
            preview_target = Some((i, (line.start_ms - offset_ms).max(0)));
        }
        idx
    } else {
        None
    };

    // Pre-compute floating seek pill rect so tapping "▶ 01:23" never leaks through
    // to the lyric line underneath on mobile touchscreens.
    let guide_seek_rect = if !selection_mode
        && !state.lyrics_auto_scroll
        && !scrubbing_bar
        && preview_target.is_some()
    {
        let cy = scroll_vp_rect.center().y;
        Some(Rect::from_center_size(
            pos2(scroll_vp_rect.right() - 36.0, cy),
            vec2(72.0, 26.0),
        ))
    } else {
        None
    };
    let pointer_on_guide_pill =
        interact_pos.is_some_and(|p| guide_seek_rect.is_some_and(|r| r.expand(5.0).contains(p)));

    let mut scroll_area = ScrollArea::vertical()
        .id_salt(("busic_lyrics_scroll", &track_id))
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .max_height(scroll_h)
        .auto_shrink([false, false]);
    if let Some(y) = driven_scroll_y.or(manual_scroll_override) {
        scroll_area = scroll_area.vertical_scroll_offset(y);
    }

    let scroll_out = scroll_area.show(ui, |ui| {
        ui.set_width(avail_w);
        ui.spacing_mut().item_spacing.y = 0.0;
        if state.lyrics_loading {
            ui.add_space(scroll_h * 0.34);
            ui.vertical_centered(|ui| {
                let (dr, _) = ui.allocate_exact_size(vec2(60.0, 22.0), Sense::hover());
                for i in 0..3 {
                    let lift = (time_s * 5.0 - i as f32 * 0.85).sin().max(0.0);
                    let cx = dr.center().x + (i as f32 - 1.0) * 16.0;
                    let cy = dr.center().y - lift * 5.0;
                    ui.painter().circle_filled(
                        pos2(cx, cy),
                        3.8 + lift * 1.2,
                        sc.ink.gamma_multiply(0.82),
                    );
                }
                ctx.request_repaint();
                ui.add_space(10.0);
                ui.label(
                    RichText::new(state.t("正在加载歌词…", "Loading lyrics…"))
                        .size(14.5)
                        .color(sc.ink.gamma_multiply(0.72)),
                );
            });
            return;
        }

        let Some(parsed) = state.current_lyrics.as_ref() else {
            ui.add_space(scroll_h * 0.24);
            ui.vertical_centered(|ui| {
                let (sr, _) = ui.allocate_exact_size(vec2(76.0, 76.0), Sense::hover());
                paint_scallop(
                    ui.painter(),
                    sr.center(),
                    35.0,
                    29.5,
                    12,
                    time_s * 0.18,
                    sc.pill_bg,
                );
                paint_icon(
                    ui.painter(),
                    sr.center(),
                    26.0,
                    Icon::Lyrics,
                    sc.ink.gamma_multiply(0.84),
                );
                ui.add_space(14.0);
                bold_label(
                    ui,
                    state.t("暂无歌词", "No lyrics found"),
                    19.0,
                    sc.ink.gamma_multiply(0.90),
                );
                ui.add_space(14.0);
                if filled_pill_button(
                    ui,
                    state.t("匹配歌词", "Match Lyrics"),
                    Some(Icon::Search),
                    sc.accent,
                    sc.on_accent,
                )
                .clicked()
                {
                    if let Some(t) = &state.playback.current_track {
                        state.lyrics_search_query = format!("{} {}", t.title, t.artist);
                    }
                    state.show_lyrics_search_sheet = true;
                    state.trigger_lyrics_search();
                }
            });
            return;
        };

        if parsed.is_pure_music {
            ui.add_space(scroll_h * 0.28);
            ui.vertical_centered(|ui| {
                let (sr, _) = ui.allocate_exact_size(vec2(78.0, 78.0), Sense::hover());
                paint_scallop(
                    ui.painter(),
                    sr.center(),
                    36.0,
                    30.5,
                    12,
                    if state.playback.is_playing {
                        time_s * 0.26
                    } else {
                        0.0
                    },
                    sc.pill_bg,
                );
                paint_icon(
                    ui.painter(),
                    sr.center(),
                    26.0,
                    Icon::MusicNote,
                    sc.ink.gamma_multiply(0.88),
                );
                ui.add_space(14.0);
                bold_label(
                    ui,
                    state.t("纯音乐，请欣赏", "Instrumental"),
                    19.0,
                    sc.ink.gamma_multiply(0.88),
                );
            });
            return;
        }

        let Some(cache) = layout_cache.as_ref() else {
            return;
        };

        ui.add_space(top_pad);

        // Intro instrumental interlude 3-dot breather before first vocal line
        if show_intro_dots {
            paint_interlude_dots(
                ui,
                avail_w,
                centered,
                intro_frac,
                time_s,
                state.playback.is_playing,
                sc.ink,
            );
            ui.add_space(14.0);
        }

        let vp = ui.clip_rect();
        let content_top_screen_y = ui.cursor().min.y;
        let vis_min_y = (vp.top() - content_top_screen_y) - 90.0;
        let vis_max_y = (vp.bottom() - content_top_screen_y) + 90.0;
        let (first_vis, end_vis) = visible_line_range(&cache.lines, vis_min_y, vis_max_y);

        // Virtualized top spacer — skips ALL off-screen lines above viewport with 0 shaping work!
        if first_vis > 0
            && let Some(first_line) = cache.lines.get(first_vis)
            && first_line.y_top > 0.0
        {
            ui.add_space(first_line.y_top);
        }

        let manual_browsing = !selection_mode && !state.lyrics_auto_scroll && !scrubbing_bar;
        let mut saw_unlaid_slot = false;

        for idx in first_vis..end_vis {
            let line = &parsed.lines[idx];
            let slot = &cache.lines[idx];
            let is_active = active_idx_for_frame == Some(idx);
            let is_preview = manual_browsing && preview_idx == Some(idx);
            let dist = active_idx_for_frame.map(|a| a.abs_diff(idx)).unwrap_or(2);
            let is_selected = selection_mode && state.lyrics_selected_indices.contains(&idx);
            let focus =
                focus_weights
                    .get(idx)
                    .copied()
                    .unwrap_or(if is_active { 1.0 } else { 0.0 });
            let hold_progress = match lp_state {
                Some(lp) if !lp.triggered && lp.line_idx == idx => {
                    ((now_s - lp.start_time - 0.08) / (LONG_PRESS_DURATION_S - 0.08))
                        .clamp(0.0, 1.0) as f32
                }
                _ => 0.0,
            };

            let line_resp = if let Some(cached_line) = slot.laid_out.as_ref() {
                paint_cached_lyric_line(
                    ui,
                    vp,
                    line,
                    cached_line,
                    slot.block_height,
                    pos_ms,
                    is_active,
                    is_preview,
                    manual_browsing,
                    dist,
                    focus,
                    centered,
                    karaoke && !selection_mode,
                    selection_mode,
                    is_selected,
                    hold_progress,
                    avail_w,
                    &sc,
                )
            } else {
                saw_unlaid_slot = true;
                ui.allocate_exact_size(vec2(avail_w, slot.block_height), Sense::click())
                    .1
            };

            // Begin long-press tracking on initial touch-down inside visible scroll viewport
            if !selection_mode
                && primary_pressed
                && !pointer_on_guide_pill
                && let Some(pos) = interact_pos
                && scroll_vp_rect.contains(pos)
                && line_resp.rect.contains(pos)
            {
                started_long_press = Some(LyricLongPressState {
                    line_idx: idx,
                    start_time: now_s,
                    origin: pos,
                    triggered: false,
                });
            }

            // Tap-to-seek (normal mode) or tap-to-toggle (selection mode) — never misfires after drag/long-press/guide tap
            if line_resp.clicked()
                && !pointer_on_guide_pill
                && !ptr_tracker.dragged_vertical
                && suppress_click_line != Some(idx)
            {
                if selection_mode {
                    toggle_select_idx = Some(idx);
                } else {
                    seek_request = Some(((line.start_ms - offset_ms).max(0), true));
                }
            }

            // Instrumental bridge 3-dot breather overlaid cleanly in the inter-line gap (zero height jump!)
            let mut bridge_drawn = false;
            if !selection_mode
                && is_active
                && let Some(next_line) = parsed.lines.get(idx + 1)
            {
                let cur_end = if line.end_ms > line.start_ms {
                    line.end_ms
                } else {
                    line.start_ms + 3000
                };
                let gap = next_line.start_ms - cur_end;
                if gap >= 4500 && pos_ms > cur_end + 350 && pos_ms < next_line.start_ms {
                    let frac = ((pos_ms - cur_end) as f32 / gap.max(1) as f32).clamp(0.0, 1.0);
                    paint_interlude_dots(
                        ui,
                        avail_w,
                        centered,
                        frac,
                        time_s,
                        state.playback.is_playing,
                        sc.ink,
                    );
                    bridge_drawn = true;
                }
            }

            if idx + 1 < parsed.lines.len() {
                let rem_gap = if bridge_drawn {
                    (LYRICS_LINE_GAP - 16.0).max(0.0)
                } else {
                    LYRICS_LINE_GAP
                };
                if rem_gap > 0.0 {
                    ui.add_space(rem_gap);
                }
            }
        }

        // Virtualized bottom spacer — skips ALL off-screen lines below viewport!
        let painted_bottom = if end_vis > 0
            && let Some(last_vis) = cache.lines.get(end_vis - 1)
        {
            let gap_after = if end_vis < cache.lines.len() {
                LYRICS_LINE_GAP
            } else {
                0.0
            };
            last_vis.y_top + last_vis.block_height + gap_after
        } else {
            0.0
        };
        let remaining_lines_h = (cache.total_lines_height - painted_bottom).max(0.0);
        if remaining_lines_h > 0.0 {
            ui.add_space(remaining_lines_h);
        }

        if !selection_mode && !parsed.credits.is_empty() {
            ui.add_space(14.0);
            for credit in &parsed.credits {
                let (cr, _) = ui.allocate_exact_size(vec2(avail_w, 18.0), Sense::hover());
                let edge = lyric_edge_fade(cr, vp, false);
                if edge > 0.02 {
                    ui.painter().text(
                        cr.center(),
                        Align2::CENTER_CENTER,
                        credit,
                        font_regular(12.0),
                        sc.ink.gamma_multiply(0.45 * edge),
                    );
                }
            }
        }

        if saw_unlaid_slot {
            ctx.request_repaint();
        }

        ui.add_space(bottom_pad);
    });

    // Observe actual scroll offset for seamless spring handoff & fling-inertia detection
    let actual_scroll_y = scroll_out.state.clamped_offset().y;
    let coasting = (actual_scroll_y - ptr_tracker.last_scroll_y).abs() > 0.5;
    if !selection_mode
        && !state.lyrics_auto_scroll
        && (coasting || (primary_down && ptr_tracker.in_viewport))
    {
        state.lyrics_last_manual_scroll = Some(Instant::now());
    }
    ptr_tracker.last_scroll_y = actual_scroll_y;
    ctx.data_mut(|d| {
        d.insert_temp(ptr_id, ptr_tracker);
        if let Some(mut sp) = d.get_temp::<LyricScrollSpring>(scroll_spring_id) {
            sp.last_observed_scroll_y = actual_scroll_y;
            d.insert_temp(scroll_spring_id, sp);
        }
    });

    if scroll_spring_moving || focus_animating {
        ctx.request_repaint();
    } else if prewarm_more_pending {
        ctx.request_repaint_after(Duration::from_millis(16));
    }

    if let Some(new_lp) = started_long_press {
        lp_state = Some(new_lp);
        ctx.request_repaint_after(Duration::from_millis(16));
    }
    ctx.data_mut(|d| d.insert_temp(lp_id, lp_state));

    if let Some(idx) = toggle_select_idx {
        if !state.lyrics_selected_indices.remove(&idx) {
            state.lyrics_selected_indices.insert(idx);
        }
    }

    // Manual-scroll floating seek pill ("▶ 01:23") anchored cleanly on the right without
    // drawing a strikethrough line across the highlighted preview lyric text.
    if !selection_mode
        && !state.lyrics_auto_scroll
        && !scrubbing_bar
        && let (Some((_, target_ms)), Some(pill_rect)) = (preview_target, guide_seek_rect)
    {
        let cy = pill_rect.center().y;
        let lbl = format_duration_ms(target_ms);
        let p_resp = ui.interact(
            pill_rect,
            Id::unique("lyrics_center_seek_pill"),
            Sense::click(),
        );
        let p_sc = animate_spring(
            &ctx,
            Id::unique("lyrics_seek_pill_sc"),
            if p_resp.is_pointer_button_down_on() {
                0.92
            } else {
                1.0
            },
            SpringSpec::FAST_SPATIAL,
        );
        let p_draw = Rect::from_center_size(pill_rect.center(), pill_rect.size() * p_sc);
        ui.painter()
            .rect_filled(p_draw, CornerRadius::same(13), sc.accent);
        paint_icon(
            ui.painter(),
            pos2(p_draw.left() + 13.0, cy),
            10.5 * p_sc,
            Icon::Play,
            sc.on_accent,
        );
        paint_bold_text(
            ui.painter(),
            pos2(p_draw.left() + 23.0, cy),
            Align2::LEFT_CENTER,
            &lbl,
            11.2,
            sc.on_accent,
        );
        if p_resp.clicked() {
            seek_request = Some((target_ms, true));
        }
    }

    if let Some((ms, auto_play)) = seek_request {
        state.engine.seek_to(ms);
        if auto_play && !state.playback.is_playing {
            state.engine.play();
        }
        state.lyrics_auto_scroll = true;
        state.lyrics_last_manual_scroll = None;
        ctx.data_mut(|d| {
            d.insert_temp(
                clock_id,
                LyricClockState {
                    track_id: track_id.clone(),
                    smooth_ms: ms as f64,
                    last_time_s: now_s,
                    initialized: true,
                },
            );
        });
        ctx.request_repaint();
    }

    ui.add_space(8.0);

    let has_trans = state
        .current_lyrics
        .as_ref()
        .map(|l| l.has_translation)
        .unwrap_or(false);
    let has_roma = state
        .current_lyrics
        .as_ref()
        .map(|l| l.has_romaji)
        .unwrap_or(false);

    // ===== Selection Mode Contextual Multi-Select Action Bar =====
    if state.lyrics_selection_mode {
        let selected_count = state.lyrics_selected_indices.len();
        let all_selected = total_lines > 0 && selected_count >= total_lines;

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;

            let cancel_lbl = state.t("取消", "Cancel");
            if lyrics_pill_chip(ui, "sel_cancel", cancel_lbl, false, false, &sc).clicked() {
                state.clear_lyrics_selection();
                state.lyrics_auto_scroll = true;
            }

            ui.add_space(2.0);
            let count_txt = if state.is_zh() {
                format!("已选 {selected_count} 句")
            } else {
                format!("{selected_count} selected")
            };
            bold_label(ui, &count_txt, 13.2, sc.ink);

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;

                let sel_all_lbl = if all_selected {
                    state.t("取消全选", "Clear")
                } else {
                    state.t("全选", "All")
                };
                if lyrics_pill_chip(ui, "sel_all", sel_all_lbl, all_selected, false, &sc).clicked()
                {
                    if all_selected {
                        state.lyrics_selected_indices.clear();
                    } else {
                        state.lyrics_selected_indices = (0..total_lines).collect();
                    }
                }

                if has_roma
                    && lyrics_pill_chip(ui, "sel_roma", "音", show_roma, false, &sc).clicked()
                {
                    state.toggle_lyrics_romaji();
                }

                if has_trans
                    && lyrics_pill_chip(ui, "sel_trans", "译", show_trans, false, &sc).clicked()
                {
                    state.toggle_lyrics_translation();
                }
            });
        });

        ui.add_space(12.0);

        let (cta_slot, cta_resp) = ui.allocate_exact_size(
            vec2(avail_w, 46.0),
            if selected_count > 0 {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        let cta_sc = animate_spring(
            &ctx,
            Id::unique("lyrics_sel_copy_sc"),
            if selected_count > 0 && cta_resp.is_pointer_button_down_on() {
                0.96
            } else {
                1.0
            },
            SpringSpec::FAST_SPATIAL,
        );
        let cta_rect = Rect::from_center_size(cta_slot.center(), cta_slot.size() * cta_sc);
        let (cta_bg, cta_fg) = if selected_count > 0 {
            (sc.accent, sc.on_accent)
        } else {
            (sc.pill_bg, sc.ink.gamma_multiply(0.52))
        };
        ui.painter()
            .rect_filled(cta_rect, CornerRadius::same(23), cta_bg);

        let cta_lbl = if selected_count > 0 {
            if state.is_zh() {
                format!("复制所选歌词 ({selected_count})")
            } else {
                format!("Copy Selected ({selected_count})")
            }
        } else {
            state
                .t("点选歌词进行多选复制", "Tap lines to select")
                .to_string()
        };
        let galley = ui
            .painter()
            .layout_no_wrap(cta_lbl.clone(), font_bold(14.0), cta_fg);
        let icon_span = if selected_count > 0 { 22.0 } else { 0.0 };
        let start_x = cta_rect.center().x - (galley.size().x + icon_span) * 0.5;
        if selected_count > 0 {
            paint_icon(
                ui.painter(),
                pos2(start_x + 7.5, cta_rect.center().y),
                15.0 * cta_sc,
                Icon::Copy,
                cta_fg,
            );
            paint_bold_text(
                ui.painter(),
                pos2(start_x + 22.0, cta_rect.center().y),
                Align2::LEFT_CENTER,
                &cta_lbl,
                14.0,
                cta_fg,
            );
        } else {
            paint_medium_text(
                ui.painter(),
                cta_rect.center(),
                Align2::CENTER_CENTER,
                &cta_lbl,
                13.5,
                cta_fg,
            );
        }

        if selected_count > 0 && cta_resp.clicked() {
            if let Some(parsed) = &state.current_lyrics {
                let indices: Vec<usize> = state.lyrics_selected_indices.iter().copied().collect();
                let copied = parsed.to_copyable_text_for_indices(
                    &indices,
                    state.settings.lyrics_settings.secondary_mode,
                );
                if !copied.trim().is_empty() {
                    state.platform.copy_to_clipboard(&copied);
                    ctx.copy_text(copied);
                    let msg = if state.is_zh() {
                        format!("已复制 {} 句歌词", indices.len())
                    } else {
                        format!("Copied {} lyric lines", indices.len())
                    };
                    state.show_toast(msg);
                }
            }
            state.clear_lyrics_selection();
            state.lyrics_auto_scroll = true;
        }
        return;
    }

    // ===== Clean Borderless Lyrics Pill Toolbar =====
    let has_custom_offset = offset_ms != 0;
    let show_return_current = !state.lyrics_auto_scroll
        && !scrubbing_bar
        && total_lines > 0
        && state
            .current_lyrics
            .as_ref()
            .is_some_and(|l| !l.is_pure_music);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;

        if has_trans && lyrics_pill_chip(ui, "bar_trans", "译", show_trans, false, &sc).clicked() {
            state.toggle_lyrics_translation();
        }
        if has_roma && lyrics_pill_chip(ui, "bar_roma", "音", show_roma, false, &sc).clicked() {
            state.toggle_lyrics_romaji();
        }
        if show_return_current
            && lyrics_pill_chip(
                ui,
                "bar_return_current",
                state.t("回到当前", "Now"),
                true,
                false,
                &sc,
            )
            .clicked()
        {
            state.lyrics_auto_scroll = true;
            state.lyrics_last_manual_scroll = None;
            ctx.request_repaint();
        }

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;

            if lyrics_pill_chip(ui, "bar_aa", "Aa", false, has_custom_offset, &sc).clicked() {
                state.show_lyrics_settings_sheet = true;
            }

            if lyrics_pill_chip(ui, "bar_match", state.t("匹配", "Match"), false, false, &sc)
                .clicked()
            {
                if let Some(t) = &state.playback.current_track {
                    state.lyrics_search_query = format!("{} {}", t.title, t.artist);
                }
                state.show_lyrics_search_sheet = true;
                state.trigger_lyrics_search();
            }
        });
    });

    // ===== Compact Slim Playback Strip with Live-Preview Scrubbing (Full mode) =====
    if show_bottom_controls {
        ui.add_space(6.0);

        let dur_ms = state
            .playback
            .duration_ms
            .max(
                state
                    .playback
                    .current_track
                    .as_ref()
                    .map(|t| t.duration_ms)
                    .unwrap_or(0),
            )
            .max(1);
        let (p_bar_r, p_bar_resp) =
            ui.allocate_exact_size(vec2(avail_w, 26.0), Sense::click_and_drag());
        ctx.data_mut(|d| d.insert_temp(lyrics_progress_bar_rect_id(), p_bar_r));

        let is_scrubbing = p_bar_resp.dragged() || state.seek_drag_ms.is_some();
        if p_bar_resp.dragged() || p_bar_resp.clicked() {
            if let Some(p) = p_bar_resp.interact_pointer_pos() {
                let f = ((p.x - p_bar_r.left()) / p_bar_r.width().max(1.0)).clamp(0.0, 1.0);
                let target = (f * dur_ms as f32).round() as i64;
                if p_bar_resp.clicked() {
                    state.seek_drag_ms = None;
                    state.engine.seek_to(target);
                    state.lyrics_auto_scroll = true;
                    state.lyrics_last_manual_scroll = None;
                } else {
                    state.seek_drag_ms = Some(target);
                    state.lyrics_auto_scroll = true;
                    state.lyrics_last_manual_scroll = None;
                }
            }
        }
        if p_bar_resp.drag_stopped() {
            if let Some(target) = state.seek_drag_ms.take() {
                state.engine.seek_to(target);
                state.lyrics_auto_scroll = true;
                state.lyrics_last_manual_scroll = None;
            }
        }

        let display_pos = state.seek_drag_ms.unwrap_or(smooth_playback_ms).max(0);
        let frac = (display_pos as f32 / dur_ms as f32).clamp(0.0, 1.0);
        let scrub_bloom = animate_spring(
            &ctx,
            Id::unique("lyrics_pbar_bloom"),
            if is_scrubbing { 1.0 } else { 0.0 },
            SpringSpec::FAST_SPATIAL,
        )
        .clamp(0.0, 1.0);
        let track_h = egui::lerp(3.5f32..=5.5f32, scrub_bloom);
        let track_r = Rect::from_center_size(p_bar_r.center(), vec2(avail_w, track_h));
        ui.painter()
            .rect_filled(track_r, CornerRadius::same(3), sc.wave_unplayed);
        let fill_w = (avail_w * frac).max(if frac > 0.002 { 3.5 } else { 0.0 });
        if fill_w > 0.5 {
            ui.painter().rect_filled(
                Rect::from_min_size(track_r.min, vec2(fill_w, track_h)),
                CornerRadius::same(3),
                sc.accent,
            );
        }
        let thumb_r = egui::lerp(4.2f32..=7.0f32, scrub_bloom);
        let thumb_x = (track_r.left() + avail_w * frac)
            .clamp(track_r.left() + thumb_r, track_r.right() - thumb_r);
        ui.painter()
            .circle_filled(pos2(thumb_x, track_r.center().y), thumb_r, sc.accent);

        ui.add_space(2.0);
        let (row_r, _) = ui.allocate_exact_size(vec2(avail_w, 46.0), Sense::hover());
        let cy = row_r.center().y;

        // Flanking monospace timestamps
        ui.painter().text(
            pos2(row_r.left(), cy),
            Align2::LEFT_CENTER,
            format_duration_ms(display_pos),
            egui::FontId::monospace(11.5),
            sc.ink
                .gamma_multiply(if is_scrubbing { 0.96 } else { 0.68 }),
        );
        ui.painter().text(
            pos2(row_r.right(), cy),
            Align2::RIGHT_CENTER,
            format_duration_ms(dur_ms),
            egui::FontId::monospace(11.5),
            sc.ink.gamma_multiply(0.68),
        );

        // Centered Prev | Morphing Play/Pause Pill | Next
        let cx = row_r.center().x;
        let prev_r = Rect::from_center_size(pos2(cx - 64.0, cy), vec2(40.0, 40.0));
        let prev_resp = ui.interact(prev_r, Id::unique("lyrics_prev"), Sense::click());
        let psc = animate_spring(
            &ctx,
            Id::unique("lyrics_prev_sc"),
            if prev_resp.is_pointer_button_down_on() {
                0.88
            } else {
                1.0
            },
            SpringSpec::FAST_SPATIAL,
        );
        paint_icon(
            ui.painter(),
            prev_r.center(),
            20.0 * psc,
            Icon::Prev,
            sc.ink.gamma_multiply(0.88),
        );
        if prev_resp.clicked() {
            state.engine.skip_previous();
        }

        let fab_r = Rect::from_center_size(pos2(cx, cy), vec2(58.0, 44.0));
        let fab_resp = ui.interact(fab_r, Id::unique("lyrics_play_fab"), Sense::click());
        let fm = animate_spring(
            &ctx,
            Id::unique("lyrics_fab_morph"),
            if state.playback.is_playing { 1.0 } else { 0.0 },
            SpringSpec::DEFAULT_SPATIAL,
        )
        .clamp(0.0, 1.0);
        let fsc = animate_spring(
            &ctx,
            Id::unique("lyrics_fab_sc"),
            if fab_resp.is_pointer_button_down_on() {
                0.90
            } else {
                1.0
            },
            SpringSpec::FAST_SPATIAL,
        );
        let fdraw = Rect::from_center_size(fab_r.center(), fab_r.size() * fsc);
        let fr = egui::lerp(22.0f32..=15.0f32, fm).round() as u8;
        ui.painter()
            .rect_filled(fdraw, CornerRadius::same(fr), sc.accent);
        paint_icon(
            ui.painter(),
            fdraw.center(),
            19.0 * fsc,
            if state.playback.is_playing {
                Icon::Pause
            } else {
                Icon::Play
            },
            sc.on_accent,
        );
        if fab_resp.clicked() {
            state.engine.toggle_play_pause();
        }

        let next_r = Rect::from_center_size(pos2(cx + 64.0, cy), vec2(40.0, 40.0));
        let next_resp = ui.interact(next_r, Id::unique("lyrics_next"), Sense::click());
        let nsc = animate_spring(
            &ctx,
            Id::unique("lyrics_next_sc"),
            if next_resp.is_pointer_button_down_on() {
                0.88
            } else {
                1.0
            },
            SpringSpec::FAST_SPATIAL,
        );
        paint_icon(
            ui.painter(),
            next_r.center(),
            20.0 * nsc,
            Icon::Next,
            sc.ink.gamma_multiply(0.88),
        );
        if next_resp.clicked() {
            state.engine.skip_next();
        }
    } else {
        ctx.data_mut(|d| d.insert_temp(lyrics_progress_bar_rect_id(), Rect::NOTHING));
    }
}

#[inline]
fn lyric_edge_fade(rect: Rect, vp: Rect, selection_mode: bool) -> f32 {
    if selection_mode {
        let top_f = smoothstep(-4.0, 26.0, rect.top() - vp.top());
        let bot_f = smoothstep(-4.0, 30.0, vp.bottom() - rect.bottom());
        top_f * bot_f
    } else {
        let top_f = smoothstep(2.0, 54.0, rect.top() - vp.top());
        let bot_f = smoothstep(2.0, 58.0, vp.bottom() - rect.bottom());
        top_f * bot_f
    }
}

fn paint_interlude_dots(
    ui: &mut Ui,
    avail_w: f32,
    centered: bool,
    progress: f32,
    time_s: f32,
    playing: bool,
    ink: Color32,
) {
    let (r, _) = ui.allocate_exact_size(vec2(avail_w, 16.0), Sense::hover());
    let start_x = if centered {
        r.center().x - 16.0
    } else {
        r.left() + 6.0
    };
    let cy = r.center().y;
    for i in 0..3 {
        let seg_start = i as f32 / 3.0;
        let fill = ((progress - seg_start) * 3.0).clamp(0.0, 1.0);
        let pulse = if playing {
            0.5 + 0.5 * (time_s * 3.4 - i as f32 * 0.9).sin()
        } else {
            0.3
        };
        let alpha = (0.28 + 0.52 * fill + 0.20 * pulse).clamp(0.0, 1.0);
        let rad = 3.2 + 1.0 * fill + 0.4 * pulse;
        ui.painter().circle_filled(
            pos2(start_x + i as f32 * 14.0, cy),
            rad,
            ink.gamma_multiply(alpha),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_cached_lyric_line(
    ui: &mut Ui,
    vp: Rect,
    line: &LyricLine,
    cached: &CachedLyricLine,
    block_height: f32,
    pos_ms: i64,
    is_active: bool,
    is_preview: bool,
    manual_browsing: bool,
    distance: usize,
    focus: f32,
    centered: bool,
    karaoke: bool,
    selection_mode: bool,
    is_selected: bool,
    hold_progress: f32,
    avail_w: f32,
    sc: &StageColors,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(avail_w, block_height), Sense::click());
    let edge = lyric_edge_fade(rect, vp, selection_mode);
    if edge <= 0.01 {
        return resp;
    }

    let sel_pad_x = if selection_mode { 10.0 } else { 4.0 };
    let sel_pad_y = if selection_mode { 8.0 } else { 4.0 };
    let checkbox_reserve = if selection_mode { 30.0 } else { 0.0 };
    let effective_centered = centered && !selection_mode;
    let secondary_align = !selection_mode && !centered && line.is_duet;

    // Selection card or long-press charging highlight / manual preview glow
    if selection_mode {
        if is_selected {
            ui.painter().rect_filled(
                rect,
                CornerRadius::same(16),
                sc.accent
                    .gamma_multiply((if sc.dark { 0.24 } else { 0.14 }) * edge),
            );
            ui.painter().rect_stroke(
                rect,
                CornerRadius::same(16),
                Stroke::new(1.2, sc.accent.gamma_multiply(0.68 * edge)),
                egui::StrokeKind::Inside,
            );
        } else if resp.is_pointer_button_down_on() || resp.hovered() {
            ui.painter().rect_filled(
                rect,
                CornerRadius::same(16),
                sc.pill_hover.gamma_multiply(edge),
            );
        }

        let cb_center = pos2(rect.left() + 18.0, rect.top() + sel_pad_y + 12.0);
        if is_selected {
            ui.painter()
                .circle_filled(cb_center, 10.0, sc.accent.gamma_multiply(edge));
            paint_icon(
                ui.painter(),
                cb_center,
                12.0,
                Icon::Check,
                sc.on_accent.gamma_multiply(edge),
            );
        } else {
            ui.painter().circle_stroke(
                cb_center,
                9.5,
                Stroke::new(1.6, sc.ink.gamma_multiply(0.46 * edge)),
            );
        }
    } else if hold_progress > 0.01 {
        ui.painter().rect_filled(
            rect.expand2(vec2(4.0, 2.0)),
            CornerRadius::same(16),
            Color32::from_rgba_unmultiplied(
                sc.ink.r(),
                sc.ink.g(),
                sc.ink.b(),
                (hold_progress * 34.0 * edge) as u8,
            ),
        );
    } else if is_preview {
        ui.painter().rect_filled(
            rect.expand2(vec2(4.0, 1.0)),
            CornerRadius::same(14),
            Color32::from_rgba_unmultiplied(
                sc.ink.r(),
                sc.ink.g(),
                sc.ink.b(),
                ((if sc.dark { 22.0 } else { 15.0 }) * edge) as u8,
            ),
        );
    }

    let text_rect = Rect::from_min_max(
        pos2(
            rect.left() + sel_pad_x + checkbox_reserve,
            rect.top() + sel_pad_y,
        ),
        pos2(rect.right() - sel_pad_x, rect.bottom() - sel_pad_y),
    );

    // Smooth GPU scale: active line settles cleanly at 1.0 (native pixels), inactive gently at 0.89
    let target_scale = if selection_mode {
        1.0
    } else {
        let base_sc = egui::lerp(0.89f32..=1.0f32, focus);
        let preview_boost = if is_preview && focus < 0.5 { 0.04 } else { 0.0 };
        let press_dip = if resp.is_pointer_button_down_on() {
            0.975
        } else {
            1.0
        };
        ((base_sc + preview_boost).min(1.0)) * press_dip
    };

    let needs_gpu_scale = (target_scale - 1.0).abs() > 0.002;
    let start_shape_idx = needs_gpu_scale.then(|| {
        ui.ctx()
            .graphics(|gx| gx.get(ui.layer_id()).map_or(ShapeIdx(0), |l| l.next_idx()))
    });

    // Smooth opacity ramp (with higher visibility while manually browsing lyrics)
    let inactive_alpha = if selection_mode {
        if is_selected {
            1.0
        } else if is_active {
            0.84
        } else {
            0.62
        }
    } else if is_preview {
        0.94
    } else if manual_browsing {
        0.48
    } else {
        match distance {
            1 => 0.50,
            2 => 0.34,
            _ => 0.22,
        }
    };
    let active_weight = if selection_mode {
        if is_selected { 1.0 } else { 0.0 }
    } else {
        focus
    };
    let line_alpha = egui::lerp(inactive_alpha..=1.0f32, active_weight);
    let lift_y = if selection_mode { 0.0 } else { -1.5 * focus };
    let faux_bold = !has_native_bold_cjk();
    let painter = ui.painter();

    let karaoke_rows = cached
        .word_rows
        .as_deref()
        .filter(|rows| !selection_mode && karaoke && !rows.is_empty() && focus > 0.03);
    if let Some(word_rows) = karaoke_rows {
        let dim_alpha = egui::lerp(inactive_alpha..=0.40f32, focus);
        let dim_color = sc.ink.gamma_multiply(dim_alpha * edge);
        let bright_color = sc.ink.gamma_multiply(line_alpha * edge);
        let mut y = text_rect.top() + lift_y;

        for row in word_rows {
            let mut x = if effective_centered {
                text_rect.center().x - row.total_width * 0.5
            } else if secondary_align {
                text_rect.right() - row.total_width
            } else {
                text_rect.left()
            };
            for word in &row.words {
                let prog = if pos_ms <= word.start_ms {
                    0.0
                } else if word.duration_ms <= 0 || pos_ms >= word.start_ms + word.duration_ms {
                    1.0
                } else {
                    (pos_ms - word.start_ms) as f32 / word.duration_ms as f32
                };
                let word_lift = -1.6 * smoothstep(0.0, 0.55, prog) * focus;
                let wpos = pos2(x, y + word_lift);

                painter.add(Shape::galley_with_override_text_color(
                    wpos,
                    Arc::clone(&word.galley),
                    dim_color,
                ));
                if prog > 0.001 {
                    let clip = Rect::from_min_size(
                        pos2(x, y + word_lift - 3.0),
                        vec2(word.width * prog + 1.5, cached.word_line_h + 6.0),
                    )
                    .intersect(vp);
                    if clip.width() > 0.1 && clip.height() > 0.1 {
                        let cp = painter.with_clip_rect(clip);
                        if faux_bold && !word.is_ascii {
                            cp.add(Shape::galley_with_override_text_color(
                                pos2(wpos.x + 0.52, wpos.y),
                                Arc::clone(&word.galley),
                                bright_color.gamma_multiply(0.88),
                            ));
                        }
                        cp.add(Shape::galley_with_override_text_color(
                            wpos,
                            Arc::clone(&word.galley),
                            bright_color,
                        ));
                    }
                }
                x += word.width;
            }
            y += cached.word_line_h;
        }
    } else {
        let text_color = sc.ink.gamma_multiply(line_alpha * edge);
        let gx = if effective_centered {
            text_rect.center().x - cached.main_galley.size().x * 0.5
        } else if secondary_align {
            text_rect.right() - cached.main_galley.size().x
        } else {
            text_rect.left()
        };
        let gpos = pos2(gx, text_rect.top() + lift_y);
        if (active_weight > 0.25 || is_selected) && faux_bold && !cached.main_is_ascii {
            let bold_strength = if is_selected {
                0.88
            } else {
                0.88 * active_weight
            };
            painter.add(Shape::galley_with_override_text_color(
                pos2(gpos.x + 0.52, gpos.y),
                Arc::clone(&cached.main_galley),
                text_color.gamma_multiply(bold_strength),
            ));
        }
        painter.add(Shape::galley_with_override_text_color(
            gpos,
            Arc::clone(&cached.main_galley),
            text_color,
        ));
    }

    // Sub-lines (background vocal, romaji, translation) painted directly from cached Galleys!
    paint_cached_sub_lines(
        painter,
        text_rect,
        text_rect.top() + cached.main_height + 4.0 + lift_y,
        cached,
        effective_centered,
        secondary_align,
        active_weight,
        is_preview,
        selection_mode,
        edge,
        sc,
    );

    if let Some(start) = start_shape_idx {
        let anchor_x = if effective_centered {
            text_rect.center().x
        } else if secondary_align {
            text_rect.right()
        } else {
            text_rect.left()
        };
        let anchor_y = text_rect.center().y.clamp(vp.top(), vp.bottom());
        let anchor = pos2(anchor_x.clamp(vp.left(), vp.right()), anchor_y);
        let tf = TSTransform::new(anchor.to_vec2() * (1.0 - target_scale), target_scale);
        ui.ctx().graphics_mut(|g| {
            let list = g.entry(ui.layer_id());
            let end = list.next_idx();
            list.transform_after_rounding_range(start, end, tf);
        });
    }

    resp
}

#[allow(clippy::too_many_arguments)]
fn paint_cached_sub_lines(
    painter: &egui::Painter,
    rect: Rect,
    mut y: f32,
    cached: &CachedLyricLine,
    centered: bool,
    secondary_align: bool,
    emphasis: f32,
    is_preview: bool,
    selection_mode: bool,
    edge_fade: f32,
    sc: &StageColors,
) {
    let place_x = |w: f32| -> f32 {
        if centered {
            rect.center().x - w * 0.5
        } else if secondary_align {
            rect.right() - w
        } else {
            rect.left()
        }
    };

    if let Some(g) = &cached.bg_galley {
        let alpha = egui::lerp(0.30f32..=0.68f32, emphasis) * edge_fade;
        let c = sc.ink.gamma_multiply(alpha);
        painter.add(Shape::galley_with_override_text_color(
            pos2(place_x(g.size().x), y),
            Arc::clone(g),
            c,
        ));
        y += g.size().y + 4.0;
    }

    if let Some(g) = &cached.roma_galley {
        let base_a = if selection_mode {
            0.52
        } else if is_preview {
            0.66
        } else {
            0.34
        };
        let alpha = egui::lerp(base_a..=0.78f32, emphasis) * edge_fade;
        let c = sc.ink.gamma_multiply(alpha);
        painter.add(Shape::galley_with_override_text_color(
            pos2(place_x(g.size().x), y),
            Arc::clone(g),
            c,
        ));
        y += g.size().y + 4.0;
    }

    if let Some(g) = &cached.trans_galley {
        let inactive_c = if selection_mode {
            sc.ink.gamma_multiply(0.58)
        } else if is_preview {
            sc.ink.gamma_multiply(0.76)
        } else {
            sc.ink.gamma_multiply(0.42)
        };
        let active_c = sc.accent.gamma_multiply(0.95);
        let c = lerp_color(inactive_c, active_c, emphasis).gamma_multiply(edge_fade);
        painter.add(Shape::galley_with_override_text_color(
            pos2(place_x(g.size().x), y),
            Arc::clone(g),
            c,
        ));
    }
}

fn lyrics_pill_chip(
    ui: &mut Ui,
    id_key: &str,
    text: &str,
    active: bool,
    show_dot: bool,
    sc: &StageColors,
) -> egui::Response {
    let bg = if active { sc.accent } else { sc.pill_bg };
    let fg = if active { sc.on_accent } else { sc.ink };
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), font_medium(12.2), Color32::WHITE);
    let w = (galley.size().x + 24.0).clamp(40.0, 96.0);
    let (slot, resp) = ui.allocate_exact_size(vec2(w, 32.0), Sense::click());
    let press_sc = animate_spring(
        ui.ctx(),
        Id::unique(("lyrics_chip_sc", id_key)),
        if resp.is_pointer_button_down_on() {
            0.91
        } else {
            1.0
        },
        SpringSpec::FAST_SPATIAL,
    );
    let r = Rect::from_center_size(slot.center(), slot.size() * press_sc);
    ui.painter().rect_filled(r, CornerRadius::same(16), bg);
    paint_medium_text(
        ui.painter(),
        r.center(),
        Align2::CENTER_CENTER,
        text,
        12.2,
        fg,
    );
    if show_dot {
        ui.painter()
            .circle_filled(pos2(r.right() - 6.0, r.top() + 6.0), 3.0, sc.accent);
    }
    resp
}

pub fn show_lyrics_settings_sheet(ctx: &egui::Context, state: &mut BusicState, theme: &BusicTheme) {
    let title = state.t("歌词设置", "Lyrics Settings").to_string();
    let cur_offset = state.current_lyric_offset_ms();
    let dismissed = modal_bottom_sheet(
        ctx,
        "lyrics_settings_sheet",
        &title,
        0.74,
        theme,
        state.insets.bottom,
        |ui| {
            let sheet_inner_w = ui.available_width().max(160.0);
            ui.spacing_mut().item_spacing.y = 3.0;

            // Card 0: Timing Offset (adaptive 5-segment connected control — never overflows narrow phones)
            egui::Frame::new()
                .fill(theme.surface_container)
                .corner_radius(segmented_item_radius(0, 4, 22, 6))
                .inner_margin(Margin::same(14))
                .show(ui, |ui| {
                    let card_w = (sheet_inner_w - 28.0).max(120.0);
                    ui.set_width(card_w);
                    ui.set_max_width(card_w);

                    let (hdr_r, _) = ui.allocate_exact_size(vec2(card_w, 24.0), Sense::hover());
                    paint_bold_text(
                        ui.painter(),
                        pos2(hdr_r.left(), hdr_r.center().y),
                        Align2::LEFT_CENTER,
                        state.t("时间偏移", "Timing Offset"),
                        14.0,
                        theme.on_surface,
                    );
                    let off_badge = format!("{:+.1}s", cur_offset as f32 / 1000.0);
                    let badge_bg = if cur_offset != 0 {
                        theme.primary_container
                    } else {
                        theme.surface_container_high
                    };
                    let badge_fg = if cur_offset != 0 {
                        theme.on_primary_container
                    } else {
                        theme.on_surface_variant
                    };
                    let bg_g = ui.painter().layout_no_wrap(
                        off_badge.clone(),
                        egui::FontId::monospace(11.8),
                        badge_fg,
                    );
                    let bw = (bg_g.size().x + 14.0).max(46.0);
                    let br = Rect::from_center_size(
                        pos2(hdr_r.right() - bw * 0.5, hdr_r.center().y),
                        vec2(bw, 22.0),
                    );
                    ui.painter()
                        .rect_filled(br, CornerRadius::same(11), badge_bg);
                    ui.painter().text(
                        br.center(),
                        Align2::CENTER_CENTER,
                        off_badge,
                        egui::FontId::monospace(11.8),
                        badge_fg,
                    );

                    ui.add_space(10.0);

                    let steps: [(&str, i64); 5] = [
                        ("-0.5s", -500),
                        ("-0.1s", -100),
                        ("0s", 0),
                        ("+0.1s", 100),
                        ("+0.5s", 500),
                    ];
                    let gap = 3.0;
                    let seg_h = 38.0;
                    let (grp_r, _) = ui.allocate_exact_size(vec2(card_w, seg_h), Sense::hover());
                    let seg_w = ((card_w - gap * 4.0) / 5.0).max(32.0);
                    for (i, (lbl, delta)) in steps.into_iter().enumerate() {
                        let sr = Rect::from_min_size(
                            pos2(grp_r.left() + i as f32 * (seg_w + gap), grp_r.top()),
                            vec2(seg_w, seg_h),
                        );
                        let resp = ui.interact(sr, Id::unique(("lyr_off_seg", i)), Sense::click());
                        let is_zero_active = delta == 0 && cur_offset == 0;
                        let m = animate_spring(
                            ctx,
                            Id::unique(("lyr_off_m", i)),
                            if is_zero_active { 1.0 } else { 0.0 },
                            SpringSpec::FAST_SPATIAL,
                        )
                        .clamp(0.0, 1.0);
                        let sc = animate_spring(
                            ctx,
                            Id::unique(("lyr_off_sc", i)),
                            if resp.is_pointer_button_down_on() {
                                0.94
                            } else {
                                1.0
                            },
                            SpringSpec::FAST_SPATIAL,
                        );
                        let draw_r = Rect::from_center_size(sr.center(), sr.size() * sc);
                        let bg =
                            lerp_color(theme.surface_container_high, theme.primary_container, m);
                        let fg =
                            lerp_color(theme.on_surface_variant, theme.on_primary_container, m);
                        let rad = connected_segment_radius(i, 5, m, 19.0, 6.0);
                        ui.painter().rect_filled(draw_r, rad, bg);
                        if is_zero_active {
                            paint_bold_text(
                                ui.painter(),
                                draw_r.center(),
                                Align2::CENTER_CENTER,
                                lbl,
                                12.2,
                                fg,
                            );
                        } else {
                            paint_medium_text(
                                ui.painter(),
                                draw_r.center(),
                                Align2::CENTER_CENTER,
                                lbl,
                                12.2,
                                fg,
                            );
                        }
                        if resp.clicked() {
                            if delta == 0 {
                                state.set_current_lyric_offset_ms(0);
                            } else {
                                state.set_current_lyric_offset_ms(cur_offset + delta);
                            }
                        }
                    }
                });

            // Card 1: Font Size
            egui::Frame::new()
                .fill(theme.surface_container)
                .corner_radius(segmented_item_radius(1, 4, 22, 6))
                .inner_margin(Margin::same(14))
                .show(ui, |ui| {
                    let card_w = (sheet_inner_w - 28.0).max(120.0);
                    ui.set_width(card_w);
                    ui.set_max_width(card_w);
                    bold_label(ui, state.t("歌词字号", "Font Size"), 14.0, theme.on_surface);
                    ui.add_space(8.0);
                    if let Some(sz) = connected_button_group(
                        ui,
                        "lyr_font_sz",
                        &[
                            (LyricFontSize::Compact, state.t("紧凑", "Compact")),
                            (LyricFontSize::Standard, state.t("标准", "Standard")),
                            (LyricFontSize::Large, state.t("大号", "Large")),
                        ],
                        state.settings.lyrics_settings.font_size,
                        theme,
                    ) {
                        state.settings.lyrics_settings.font_size = sz;
                        state.mark_dirty();
                    }
                });

            // Card 2: Alignment
            egui::Frame::new()
                .fill(theme.surface_container)
                .corner_radius(segmented_item_radius(2, 4, 22, 6))
                .inner_margin(Margin::same(14))
                .show(ui, |ui| {
                    let card_w = (sheet_inner_w - 28.0).max(120.0);
                    ui.set_width(card_w);
                    ui.set_max_width(card_w);
                    bold_label(ui, state.t("对齐方式", "Alignment"), 14.0, theme.on_surface);
                    ui.add_space(8.0);
                    if let Some(align) = connected_button_group(
                        ui,
                        "lyr_align",
                        &[
                            (LyricAlignment::Left, state.t("左对齐", "Left")),
                            (LyricAlignment::Center, state.t("居中", "Center")),
                        ],
                        state.settings.lyrics_settings.alignment,
                        theme,
                    ) {
                        state.settings.lyrics_settings.alignment = align;
                        state.mark_dirty();
                    }
                });

            // Card 3: Switches
            egui::Frame::new()
                .fill(theme.surface_container)
                .corner_radius(segmented_item_radius(3, 4, 22, 6))
                .inner_margin(Margin::same(14))
                .show(ui, |ui| {
                    let card_w = (sheet_inner_w - 28.0).max(120.0);
                    ui.set_width(card_w);
                    ui.set_max_width(card_w);
                    if settings_switch_row(
                        ui,
                        card_w,
                        state.t("逐字卡拉 OK 高亮", "Word-by-Word Sweep"),
                        &mut state.settings.lyrics_settings.enable_word_karaoke,
                        theme,
                    ) {
                        state.mark_dirty();
                    }
                    ui.add_space(10.0);
                    let mut full = state.settings.lyrics_settings.bottom_control_style
                        == LyricBottomControlStyle::Full;
                    if settings_switch_row(
                        ui,
                        card_w,
                        state.t("歌词页底部播控", "Bottom Playback Controls"),
                        &mut full,
                        theme,
                    ) {
                        state.settings.lyrics_settings.bottom_control_style = if full {
                            LyricBottomControlStyle::Full
                        } else {
                            LyricBottomControlStyle::Compact
                        };
                        state.mark_dirty();
                    }
                });
        },
    );
    if dismissed {
        state.show_lyrics_settings_sheet = false;
    }
}

fn settings_switch_row(
    ui: &mut Ui,
    row_w: f32,
    label: &str,
    value: &mut bool,
    theme: &BusicTheme,
) -> bool {
    let mut changed = false;
    ui.allocate_ui_with_layout(
        vec2(row_w, 32.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            let lbl_w = (row_w - 60.0).max(60.0);
            let clipped = truncate_to_width(ui.painter(), label, font_bold(14.0), lbl_w);
            let (lr, _) = ui.allocate_exact_size(vec2(lbl_w, 30.0), Sense::hover());
            paint_bold_text(
                ui.painter(),
                pos2(lr.left(), lr.center().y),
                Align2::LEFT_CENTER,
                &clipped,
                14.0,
                theme.on_surface,
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if toggle_switch(ui, value, theme).changed() {
                    changed = true;
                }
            });
        },
    );
    changed
}

pub fn show_lyrics_search_sheet(ctx: &egui::Context, state: &mut BusicState, theme: &BusicTheme) {
    let title = state.t("搜索匹配歌词", "Search & Match Lyrics").to_string();
    let hint = state
        .t("输入歌名或歌手…", "Song title or artist…")
        .to_string();
    let search_lbl = state.t("搜索", "Search").to_string();
    let dismissed = modal_bottom_sheet(
        ctx,
        "lyrics_search_sheet",
        &title,
        0.78,
        theme,
        state.insets.bottom,
        |ui| {
            ui.horizontal(|ui| {
                let field_w = (ui.available_width() - 86.0).max(120.0);
                let submitted = ui
                    .allocate_ui(vec2(field_w, 44.0), |ui| {
                        m3e_text_field(
                            ui,
                            &mut state.lyrics_search_query,
                            &hint,
                            Some(Icon::Search),
                            theme,
                        )
                        .1
                    })
                    .inner;
                if submitted {
                    state.trigger_lyrics_search();
                }
                if filled_pill_button(ui, &search_lbl, None, theme.primary, theme.on_primary)
                    .clicked()
                {
                    state.trigger_lyrics_search();
                }
            });

            ui.add_space(12.0);

            if state.lyrics_search_loading {
                ui.label(
                    RichText::new(state.t("搜索中…", "Searching…")).color(theme.on_surface_variant),
                );
            } else {
                let results = state.lyrics_search_results.clone();
                let len = results.len();
                ScrollArea::vertical().max_height(330.0).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    for (idx, cand) in results.iter().enumerate() {
                        let (rect, resp) = ui
                            .allocate_exact_size(vec2(ui.available_width(), 60.0), Sense::click());
                        ui.painter().rect_filled(
                            rect,
                            segmented_item_radius(idx, len, 20, 6),
                            theme.surface_container,
                        );
                        let tw = (rect.width() - 28.0).max(60.0);
                        let t_str =
                            truncate_to_width(ui.painter(), &cand.title, font_medium(14.5), tw);
                        paint_medium_text(
                            ui.painter(),
                            pos2(rect.left() + 14.0, rect.center().y - 9.0),
                            Align2::LEFT_CENTER,
                            &t_str,
                            14.5,
                            theme.on_surface,
                        );
                        let badge = cand.source.online_badge().unwrap_or("WEB");
                        ui.painter().text(
                            pos2(rect.left() + 14.0, rect.center().y + 10.5),
                            Align2::LEFT_CENTER,
                            truncate_to_width(
                                ui.painter(),
                                &format!("[{badge}] {} · {}", cand.artist, cand.album),
                                font_regular(12.0),
                                tw,
                            ),
                            font_regular(12.0),
                            theme.on_surface_variant,
                        );
                        if resp.clicked() {
                            state.apply_lyric_candidate(cand);
                        }
                    }
                });
            }
        },
    );
    if dismissed {
        state.show_lyrics_search_sheet = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smooth_lyric_clock_interpolates_without_stairstepping_and_snaps_on_seek() {
        let mut clock = LyricClockState::default();
        assert_eq!(
            step_smooth_lyric_clock(&mut clock, "t1", 1000, true, 1.0),
            1000
        );
        // Simulate 16ms frame while raw audio clock hasn't bumped yet
        let p1 = step_smooth_lyric_clock(&mut clock, "t1", 1000, true, 1.016);
        assert!(
            p1 > 1008 && p1 <= 1016,
            "expected smooth interpolation, got {p1}"
        );
        // Simulate seek jump > 140ms -> immediate snap
        let p_seek = step_smooth_lyric_clock(&mut clock, "t1", 25000, true, 1.032);
        assert_eq!(p_seek, 25000);
        // Track switch snaps cleanly
        let p_next = step_smooth_lyric_clock(&mut clock, "t2", 120, true, 1.048);
        assert_eq!(p_next, 120);
    }

    #[test]
    fn lyric_scroll_spring_converges_monotonically_without_overshoot() {
        let mut sp = LyricScrollSpring {
            track_id: "t1".to_string(),
            offset_y: 0.0,
            velocity_y: 0.0,
            last_time_s: 0.0,
            initialized: true,
            was_auto_scrolling: true,
            last_observed_scroll_y: 0.0,
        };
        let mut t = 0.0;
        let mut max_y = 0.0f32;
        for _ in 0..120 {
            t += 1.0 / 60.0;
            step_lyric_scroll_spring(&mut sp, 320.0, t);
            max_y = max_y.max(sp.offset_y);
        }
        assert!(
            (sp.offset_y - 320.0).abs() < 1.0,
            "did not converge: {}",
            sp.offset_y
        );
        assert!(max_y <= 322.0, "unexpected overshoot: {max_y}");
    }

    #[test]
    fn reentering_gap_triggers_only_after_pause_or_clock_rewind() {
        assert!(!is_reentering_gap(10.0, 10.016));
        assert!(!is_reentering_gap(10.0, 10.25));
        assert!(is_reentering_gap(10.0, 10.26));
        assert!(is_reentering_gap(10.0, 9.99));
    }

    #[test]
    fn outward_indices_expands_around_center_and_clamps_bounds() {
        assert_eq!(outward_indices(0, 0, 2, 2), Vec::<usize>::new());
        assert_eq!(outward_indices(10, 5, 2, 3), vec![5, 6, 4, 7, 3, 8]);
        assert_eq!(outward_indices(4, 0, 3, 2), vec![0, 1, 2]);
        assert_eq!(outward_indices(4, 3, 2, 5), vec![3, 2, 1]);
    }

    #[test]
    fn set_slot_height_propagates_delta_to_subsequent_slots_and_total() {
        let make_line = |ms: i64, text: &str| LyricLine {
            start_ms: ms,
            end_ms: ms + 2000,
            text: text.to_string(),
            translation: None,
            romaji: None,
            words: Vec::new(),
            is_duet: false,
            is_background: false,
            background_line: None,
        };
        let mut parsed =
            ParsedLyrics::empty("t1", busic_core::model::LyricSourceType::NeteaseLrc, None);
        parsed.lines = vec![
            make_line(0, "第一句"),
            make_line(2000, "第二句"),
            make_line(4000, "第三句"),
        ];
        let key = LyricsLayoutKey {
            track_id: "t1".to_string(),
            line_count: 3,
            content_hash: compute_lyrics_content_hash(&parsed),
            content_w_tenths: 3200,
            main_pt_tenths: 240,
            sub_pt_tenths: 140,
            ppp_hundredths: 300,
            show_trans: false,
            show_roma: false,
            selection_mode: false,
            karaoke: false,
        };
        let cfg = LyricsLayoutConfig {
            sub_pt: 14.0,
            content_w: 320.0,
            show_trans: false,
            show_roma: false,
            selection_mode: false,
            karaoke: false,
        };
        let mut cache = build_lyrics_layout_skeleton(&parsed, key, 24.0, cfg, 0.0);
        let orig_y2 = cache.lines[2].y_top;
        let orig_total = cache.total_lines_height;
        let new_h1 = cache.lines[1].block_height + 28.0;
        let delta = cache.set_slot_height(1, new_h1);
        assert!((delta - 28.0).abs() < 1e-3);
        assert_eq!(cache.lines[0].y_top, 0.0);
        assert!((cache.lines[2].y_top - (orig_y2 + 28.0)).abs() < 1e-3);
        assert!((cache.total_lines_height - (orig_total + 28.0)).abs() < 1e-3);
        assert_eq!(cache.set_slot_height(1, new_h1), 0.0);
    }
}
