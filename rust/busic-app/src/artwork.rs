use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};

use busic_core::http::{sha256_prefix_hex, shared_agent};
use egui::{Color32, ColorImage, Context, TextureHandle, TextureOptions};
use image::imageops::FilterType;

use crate::platform::SharedPlatform;

pub struct CachedArtwork {
    pub texture: TextureHandle,
    pub accent_rgb: [u8; 3],
    pub secondary_rgb: [u8; 3],
    /// 5 distinct representative colors extracted across the artwork for multi-color fluid backgrounds:
    /// `[base_mood, blob0, blob1, blob2, blob3]`.
    pub fluid_colors: [[u8; 3]; 5],
}

struct DecodedArt {
    key: String,
    width: usize,
    height: usize,
    rgba: Vec<u8>,
    accent_rgb: [u8; 3],
    secondary_rgb: [u8; 3],
    fluid_colors: [[u8; 3]; 5],
}

pub struct ArtworkCache {
    platform: SharedPlatform,
    cache_dir: PathBuf,
    entries: HashMap<String, Option<CachedArtwork>>,
    in_flight: HashSet<String>,
    tx: Sender<DecodedArt>,
    rx: Receiver<DecodedArt>,
    failed_tx: Sender<String>,
    failed_rx: Receiver<String>,
}

impl ArtworkCache {
    pub fn new(platform: SharedPlatform) -> Self {
        let cache_dir = platform.cache_dir().join("art_cache");
        let _ = std::fs::create_dir_all(&cache_dir);
        let (tx, rx) = mpsc::channel();
        let (failed_tx, failed_rx) = mpsc::channel();
        Self {
            platform,
            cache_dir,
            entries: HashMap::new(),
            in_flight: HashSet::new(),
            tx,
            rx,
            failed_tx,
            failed_rx,
        }
    }

    pub fn poll(&mut self, ctx: &Context) -> bool {
        let mut changed = false;
        while let Ok(decoded) = self.rx.try_recv() {
            self.in_flight.remove(&decoded.key);
            let img = ColorImage::from_rgba_unmultiplied(
                [decoded.width, decoded.height],
                &decoded.rgba,
            );
            let tex = ctx.load_texture(
                format!("art:{}", decoded.key),
                img,
                TextureOptions::LINEAR,
            );
            self.entries.insert(
                decoded.key,
                Some(CachedArtwork {
                    texture: tex,
                    accent_rgb: decoded.accent_rgb,
                    secondary_rgb: decoded.secondary_rgb,
                    fluid_colors: decoded.fluid_colors,
                }),
            );
            changed = true;
        }
        while let Ok(failed_key) = self.failed_rx.try_recv() {
            self.in_flight.remove(&failed_key);
            self.entries.insert(failed_key, None);
            changed = true;
        }
        changed
    }

    /// Requests artwork for `art_uri` (HTTP URL, `content://`, or local path) or fallback `track_uri`/`file_path`.
    pub fn get_or_load(
        &mut self,
        art_uri: Option<&str>,
        track_uri: Option<&str>,
        file_path: Option<&str>,
        ctx: &Context,
    ) -> Option<&CachedArtwork> {
        let key = art_uri
            .filter(|s| !s.trim().is_empty())
            .or_else(|| file_path.filter(|s| !s.trim().is_empty()))
            .or_else(|| track_uri.filter(|s| !s.trim().is_empty()))?;

        if let Some(entry) = self.entries.get(key) {
            return entry.as_ref();
        }
        if self.in_flight.contains(key) || self.in_flight.len() >= 12 {
            return None;
        }
        self.in_flight.insert(key.to_string());

        let key_owned = key.to_string();
        let art_owned = art_uri.map(ToString::to_string);
        let track_owned = track_uri.map(ToString::to_string);
        let path_owned = file_path.map(ToString::to_string);
        let platform = self.platform.clone();
        let cache_dir = self.cache_dir.clone();
        let tx = self.tx.clone();
        let failed_tx = self.failed_tx.clone();
        let repaint_ctx = ctx.clone();

        std::thread::spawn(move || {
            let bytes = fetch_art_bytes(
                &platform,
                &cache_dir,
                art_owned.as_deref(),
                track_owned.as_deref(),
                path_owned.as_deref(),
            );
            if let Some(raw) = bytes {
                if let Some(decoded) = decode_and_extract(&key_owned, &raw) {
                    let _ = tx.send(decoded);
                    repaint_ctx.request_repaint();
                    return;
                }
            }
            let _ = failed_tx.send(key_owned);
            repaint_ctx.request_repaint();
        });

        None
    }

    pub fn load_rgba_texture(
        ctx: &Context,
        name: &str,
        width: usize,
        height: usize,
        rgba: &[u8],
    ) -> TextureHandle {
        let img = ColorImage::from_rgba_unmultiplied([width, height], rgba);
        ctx.load_texture(name, img, TextureOptions::NEAREST)
    }
}

fn fetch_art_bytes(
    platform: &SharedPlatform,
    cache_dir: &Path,
    art_uri: Option<&str>,
    track_uri: Option<&str>,
    file_path: Option<&str>,
) -> Option<Vec<u8>> {
    if let Some(uri) = art_uri.filter(|s| !s.trim().is_empty()) {
        if uri.starts_with("http://") || uri.starts_with("https://") {
            let disk_path = cache_dir.join(format!("{}.img", sha256_prefix_hex(uri, 24)));
            if let Ok(cached) = std::fs::read(&disk_path) {
                if !cached.is_empty() {
                    return Some(cached);
                }
            }
            if let Ok(resp) = shared_agent()
                .get(uri)
                .header("User-Agent", "Mozilla/5.0 (Android 14; Busic)")
                .call()
            {
                if resp.status().as_u16() < 400 {
                    let mut buf = Vec::new();
                    if resp
                        .into_body()
                        .into_reader()
                        .take(4 * 1024 * 1024)
                        .read_to_end(&mut buf)
                        .is_ok()
                        && !buf.is_empty()
                    {
                        let _ = std::fs::write(&disk_path, &buf);
                        return Some(buf);
                    }
                }
            }
            return None;
        }
        if let Some(bytes) = platform.read_embedded_artwork(uri) {
            return Some(bytes);
        }
    }

    if let Some(uri) = track_uri.filter(|s| s.starts_with("content://")) {
        if let Some(bytes) = platform.read_embedded_artwork(uri) {
            return Some(bytes);
        }
    }

    if let Some(path_str) = file_path {
        let path = Path::new(path_str);
        if let Some(parent) = path.parent() {
            for name in [
                "cover.jpg",
                "cover.png",
                "folder.jpg",
                "folder.png",
                "front.jpg",
                "album.jpg",
            ] {
                let candidate = parent.join(name);
                if candidate.is_file() {
                    if let Ok(bytes) = std::fs::read(&candidate) {
                        if !bytes.is_empty() {
                            return Some(bytes);
                        }
                    }
                }
            }
        }
    }
    None
}

fn decode_and_extract(key: &str, raw: &[u8]) -> Option<DecodedArt> {
    let img = image::load_from_memory(raw).ok()?;
    let resized = if img.width() > 384 || img.height() > 384 {
        img.resize(384, 384, FilterType::Triangle)
    } else {
        img
    };
    let rgba_img = resized.to_rgba8();
    let (w, h) = rgba_img.dimensions();
    let rgba = rgba_img.into_raw();
    let (accent_rgb, secondary_rgb, fluid_colors) =
        extract_multi_color_palette(&rgba, w as usize, h as usize);
    Some(DecodedArt {
        key: key.to_string(),
        width: w as usize,
        height: h as usize,
        rgba,
        accent_rgb,
        secondary_rgb,
        fluid_colors,
    })
}

/// Extracts `(accent_rgb, average_rgb, fluid_colors[5])` from decoded RGBA artwork using a
/// combined 18-hue-bucket chromatic peak finder + 4-quadrant spatial color sampler so vibrant
/// covers yield genuinely distinct multi-color hues and minimalist covers retain rich tonal depth.
pub(crate) fn extract_multi_color_palette(
    rgba: &[u8],
    width: usize,
    height: usize,
) -> ([u8; 3], [u8; 3], [[u8; 3]; 5]) {
    if width == 0 || height == 0 || rgba.len() < width * height * 4 {
        let fallback = [
            [24, 34, 62],
            [68, 118, 224],
            [128, 86, 206],
            [42, 148, 166],
            [188, 102, 146],
        ];
        return (fallback[1], fallback[0], fallback);
    }

    const HUE_BINS: usize = 18;
    #[derive(Clone, Copy, Default)]
    struct Bin {
        sum_r: f64,
        sum_g: f64,
        sum_b: f64,
        weight: f64,
        score: f64,
    }
    let mut bins = [Bin::default(); HUE_BINS];
    let mut quad_r = [0u64; 4];
    let mut quad_g = [0u64; 4];
    let mut quad_b = [0u64; 4];
    let mut quad_n = [0u64; 4];

    let mut sum_r = 0u64;
    let mut sum_g = 0u64;
    let mut sum_b = 0u64;
    let mut count = 0u64;
    let mut best_sat = -1.0f32;
    let mut best_rgb = [52u8, 120u8, 246u8];

    // Dense ~24x24 spatial sampling grid across the cover
    let step_x = (width / 24).max(1);
    let step_y = (height / 24).max(1);
    let half_w = width / 2;
    let half_h = height / 2;

    let mut y = 0usize;
    while y < height {
        let mut x = 0usize;
        while x < width {
            let p = (y * width + x) * 4;
            let r = rgba[p];
            let g = rgba[p + 1];
            let b = rgba[p + 2];
            let a = rgba[p + 3];
            if a > 200 {
                sum_r += r as u64;
                sum_g += g as u64;
                sum_b += b as u64;
                count += 1;

                let q = (if y >= half_h { 2 } else { 0 }) + (if x >= half_w { 1 } else { 0 });
                quad_r[q] += r as u64;
                quad_g[q] += g as u64;
                quad_b[q] += b as u64;
                quad_n[q] += 1;

                let rf = r as f32 / 255.0;
                let gf = g as f32 / 255.0;
                let bf = b as f32 / 255.0;
                let maxc = rf.max(gf).max(bf);
                let minc = rf.min(gf).min(bf);
                let delta = maxc - minc;
                let sat = if maxc > 0.04 { delta / maxc } else { 0.0 };
                let luma = 0.299 * rf + 0.587 * gf + 0.114 * bf;

                // Single accent candidate (prefers vivid mid-tones)
                let accent_score = sat * (1.0 - ((luma - 0.49).abs() / 0.62).min(1.0));
                if accent_score > best_sat {
                    best_sat = accent_score;
                    best_rgb = [r, g, b];
                }

                // Multi-color hue histogram (exclude near-black & near-pure-white noise)
                if sat >= 0.09 && (0.07..=0.95).contains(&luma) && delta > 0.02 {
                    let mut hue = if (maxc - rf).abs() < 1e-6 {
                        60.0 * (((gf - bf) / delta).rem_euclid(6.0))
                    } else if (maxc - gf).abs() < 1e-6 {
                        60.0 * (((bf - rf) / delta) + 2.0)
                    } else {
                        60.0 * (((rf - gf) / delta) + 4.0)
                    };
                    if !hue.is_finite() {
                        hue = 0.0;
                    }
                    let bin_idx = ((hue / 20.0).floor() as usize) % HUE_BINS;
                    // Favor rich chromatic midtones so highlights/shadows don't wash out fluid colors
                    let luma_w = 1.0 - ((luma - 0.50).abs() * 1.15).min(0.75);
                    let w = (0.35 + 1.85 * sat * sat) * luma_w;
                    let bin = &mut bins[bin_idx];
                    bin.sum_r += r as f64 * w as f64;
                    bin.sum_g += g as f64 * w as f64;
                    bin.sum_b += b as f64 * w as f64;
                    bin.weight += w as f64;
                    bin.score += (0.25 + 1.5 * sat) as f64 * luma_w as f64;
                }
            }
            x += step_x;
        }
        y += step_y;
    }

    let avg = if count > 0 {
        [
            (sum_r / count) as u8,
            (sum_g / count) as u8,
            (sum_b / count) as u8,
        ]
    } else {
        [36, 48, 86]
    };

    // Rank chromatic hue bins by prominence * vividness
    let mut ranked_bins: Vec<(usize, [u8; 3], f64)> = bins
        .iter()
        .enumerate()
        .filter(|(_, b)| b.weight > 0.5)
        .map(|(idx, b)| {
            let rgb = [
                (b.sum_r / b.weight).round().clamp(0.0, 255.0) as u8,
                (b.sum_g / b.weight).round().clamp(0.0, 255.0) as u8,
                (b.sum_b / b.weight).round().clamp(0.0, 255.0) as u8,
            ];
            (idx, rgb, b.score)
        })
        .collect();
    ranked_bins.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));

    // Greedily pick up to 4 well-separated chromatic colors (pass 1: strict separation, pass 2: relaxed)
    let mut chosen: Vec<(Option<usize>, [u8; 3])> = Vec::with_capacity(4);
    for min_bin_dist in [2usize, 1usize] {
        for &(bin_idx, rgb, _) in &ranked_bins {
            if chosen.len() >= 4 {
                break;
            }
            let far_enough = chosen.iter().all(|(prev_bin, prev_rgb)| {
                let bin_ok = prev_bin.is_none_or(|pb| {
                    let d = pb.abs_diff(bin_idx);
                    d.min(HUE_BINS - d) >= min_bin_dist
                });
                bin_ok && rgb_dist_sq(rgb, *prev_rgb) >= if min_bin_dist >= 2 { 1800 } else { 750 }
            });
            if far_enough {
                chosen.push((Some(bin_idx), rgb));
            }
        }
    }

    // Fill any remaining slots from the 4 spatial quadrants (great for minimalist / pastel / B&W covers!)
    let mut quad_colors: Vec<[u8; 3]> = (0..4)
        .filter(|&q| quad_n[q] > 0)
        .map(|q| {
            [
                (quad_r[q] / quad_n[q]) as u8,
                (quad_g[q] / quad_n[q]) as u8,
                (quad_b[q] / quad_n[q]) as u8,
            ]
        })
        .collect();
    quad_colors.push(best_rgb);
    quad_colors.push(avg);

    for qc in quad_colors {
        if chosen.len() >= 4 {
            break;
        }
        if chosen.iter().all(|(_, prev)| rgb_dist_sq(qc, *prev) >= 500) {
            chosen.push((None, qc));
        }
    }

    // Guarantee all 4 fluid slots are populated even on a solid single-color cover
    let seed = chosen.first().map(|(_, c)| *c).unwrap_or(best_rgb);
    let mut blobs = [seed; 4];
    for (i, (_, rgb)) in chosen.iter().enumerate().take(4) {
        blobs[i] = *rgb;
    }
    if chosen.len() < 4 {
        // Synthesize subtle harmonious companion variants for ultra-minimal covers
        let fallbacks = [
            shift_rgb_warm_cool(seed, 18, 6, -14),
            shift_rgb_warm_cool(seed, -14, 10, 22),
            shift_rgb_warm_cool(seed, 12, -12, 18),
            avg,
        ];
        for slot in chosen.len()..4 {
            blobs[slot] = fallbacks[slot % fallbacks.len()];
        }
    }

    let base = chosen
        .first()
        .map(|(_, c)| [
            ((c[0] as u16 + avg[0] as u16) / 2) as u8,
            ((c[1] as u16 + avg[1] as u16) / 2) as u8,
            ((c[2] as u16 + avg[2] as u16) / 2) as u8,
        ])
        .unwrap_or(avg);

    (best_rgb, avg, [base, blobs[0], blobs[1], blobs[2], blobs[3]])
}

#[inline]
fn rgb_dist_sq(a: [u8; 3], b: [u8; 3]) -> i32 {
    let dr = a[0] as i32 - b[0] as i32;
    let dg = a[1] as i32 - b[1] as i32;
    let db = a[2] as i32 - b[2] as i32;
    dr * dr + dg * dg + db * db
}

#[inline]
fn shift_rgb_warm_cool(rgb: [u8; 3], dr: i16, dg: i16, db: i16) -> [u8; 3] {
    [
        (rgb[0] as i16 + dr).clamp(0, 255) as u8,
        (rgb[1] as i16 + dg).clamp(0, 255) as u8,
        (rgb[2] as i16 + db).clamp(0, 255) as u8,
    ]
}

pub fn color32_from_rgb(rgb: busic_core::model::RgbColor) -> Color32 {
    Color32::from_rgb(rgb.r, rgb.g, rgb.b)
}
