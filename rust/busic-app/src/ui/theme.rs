use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use egui::{
    Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, Style,
    Visuals,
};

use crate::platform::SystemMd3Scheme;

static HAS_NATIVE_BOLD_CJK: AtomicBool = AtomicBool::new(false);

pub fn has_native_bold_cjk() -> bool {
    HAS_NATIVE_BOLD_CJK.load(Ordering::Relaxed)
}

pub fn font_regular(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

pub fn font_medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("medium".into()))
}

pub fn font_bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

/// Perceptually calibrated 5-color palette driving the living multi-color fluid background
/// on Now Playing and Lyrics Stage: canvas `base` + 4 distinct cover-derived `blobs`,
/// brightened into luminous watercolor pastels in Light Mode and deepened into velvety
/// jewel tones in Dark Mode so typography & controls stay razor-sharp in both modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FluidBackgroundPalette {
    pub base: Color32,
    pub blobs: [Color32; 4],
}

/// Adaptive foreground & glass surface colors for Now Playing and Lyrics Stage that mirror
/// the light/dark polarity of `FluidBackgroundPalette`.
#[derive(Debug, Clone, Copy)]
pub struct StageColors {
    pub dark: bool,
    pub ink: Color32,
    pub pill_bg: Color32,
    pub pill_bg_strong: Color32,
    pub pill_hover: Color32,
    pub seg_thumb_bg: Color32,
    pub seg_thumb_fg: Color32,
    pub handle: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub wave_unplayed: Color32,
    pub hairline: Color32,
    pub popover_bg: Color32,
    pub popover_icon_bg: Color32,
}

impl FluidBackgroundPalette {
    /// Builds a lush, legible multi-color fluid palette from 5 raw RGB cover samples:
    /// - `dark == false` (Light Mode): brightened into airy, sunlit multi-color pastel fluid (`L ∈ [0.74, 0.95]`).
    /// - `dark == true` (Dark Mode): deepened into rich, atmospheric velvet fluid (`L ∈ [0.13, 0.45]`).
    pub fn from_cover_samples(samples: [[u8; 3]; 5], dark: bool) -> Self {
        let (_, base_c, raw_base_h) = rgb_to_oklch(samples[0]);
        // Warm parchment/cream neutrals (80..120 deg at low chroma) turn muddy olive when darkened
        // in OKLCH; in Dark Mode warm them gently toward sepia-amber, while in Light Mode preserve
        // their authentic sunlit cream/champagne paper hue!
        let adjust_hue = |h: f32, c: f32| -> f32 {
            if dark && c < 0.048 && (80.0..=120.0).contains(&h) {
                68.0 + (h - 80.0) * 0.25
            } else {
                h
            }
        };
        let base_h = adjust_hue(raw_base_h, base_c);
        let anchor_h = if base_c < 0.012 { 235.0 } else { base_h };

        let base = if dark {
            let base_chroma = if base_c < 0.015 {
                (base_c * 1.15 + 0.010).min(0.022)
            } else {
                (base_c * 0.46).clamp(0.022, 0.068)
            };
            oklch_to_rgb(0.135, base_chroma, anchor_h)
        } else {
            let base_chroma = if base_c < 0.015 {
                (base_c * 0.85 + 0.008).min(0.018)
            } else {
                (base_c * 0.30).clamp(0.014, 0.036)
            };
            oklch_to_rgb(0.945, base_chroma, anchor_h)
        };

        let (slot_l, l_min, l_max, slot_c_max) = if dark {
            // Deepened velvet plumes for Dark Mode
            (
                [0.42f32, 0.38, 0.34, 0.30],
                0.22f32,
                0.46f32,
                [0.180f32, 0.170, 0.160, 0.150],
            )
        } else {
            // Brightened luminous pastel plumes for Light Mode (distinct cover hues, high dark-ink contrast)
            (
                [0.77f32, 0.81, 0.84, 0.87],
                0.74f32,
                0.90f32,
                [0.145f32, 0.135, 0.125, 0.115],
            )
        };
        let hue_nudges = [0.0f32, 32.0, -26.0, 64.0];

        let mut used_hues: Vec<f32> = Vec::with_capacity(4);
        let mut blobs = [base; 4];

        for i in 0..4 {
            let (raw_l, raw_c, raw_h) = rgb_to_oklch(samples[i + 1]);
            // Minimalist/pastel covers have gentle chroma; preserve their authentic tint and
            // introduce soft analogous shifts so the fluid still shimmers organically.
            let mut h = if raw_c < 0.014 {
                (anchor_h + hue_nudges[i]).rem_euclid(360.0)
            } else {
                adjust_hue(raw_h, raw_c)
            };
            // Keep blobs perceptually separated in hue for genuine multi-color fluid depth
            if used_hues.iter().any(|&uh| {
                let d = (uh - h).abs();
                d.min(360.0 - d) < 24.0
            }) {
                h = (h + hue_nudges[i].max(28.0)).rem_euclid(360.0);
            }
            used_hues.push(h);

            let c = if dark {
                if raw_c < 0.028 {
                    (raw_c * 1.9 + 0.020).clamp(0.026, 0.070)
                } else {
                    (raw_c * 1.20).clamp(0.072, slot_c_max[i])
                }
            } else if raw_c < 0.028 {
                (raw_c * 1.65 + 0.022).clamp(0.026, 0.062)
            } else {
                (raw_c * 0.96).clamp(0.064, slot_c_max[i])
            };

            let l_bias = ((raw_l - 0.50) * if dark { 0.09 } else { 0.07 }).clamp(-0.04, 0.045);
            let l = (slot_l[i] + l_bias).clamp(l_min, l_max);
            blobs[i] = oklch_to_rgb(l, c, h);
        }

        Self { base, blobs }
    }

    /// Fallback multi-color fluid palette derived from a track's deterministic `ArtworkPalette`
    /// while album artwork is loading or absent.
    pub fn from_track_palette(p: busic_core::model::ArtworkPalette, dark: bool) -> Self {
        Self::from_cover_samples(
            [
                [p.end.r, p.end.g, p.end.b],
                [p.start.r, p.start.g, p.start.b],
                [p.accent.r, p.accent.g, p.accent.b],
                [p.mid.r, p.mid.g, p.mid.b],
                [
                    ((p.start.r as u16 + p.accent.r as u16) / 2) as u8,
                    ((p.mid.g as u16 + p.end.g as u16) / 2) as u8,
                    ((p.accent.b as u16 + p.start.b as u16) / 2) as u8,
                ],
            ],
            dark,
        )
    }

    pub fn lerp(&self, other: &Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        if t >= 0.995 {
            return *other;
        }
        Self {
            base: lerp_c32(self.base, other.base, t),
            blobs: [
                lerp_c32(self.blobs[0], other.blobs[0], t),
                lerp_c32(self.blobs[1], other.blobs[1], t),
                lerp_c32(self.blobs[2], other.blobs[2], t),
                lerp_c32(self.blobs[3], other.blobs[3], t),
            ],
        }
    }
}

/// Pure Material Design 3 Tonal Color Scheme sourced directly from Android 14+
/// system wallpaper dynamic colors (`android.R.color.system_*`) or synthesized
/// via Material 3 Tonal Spot perceptual color generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BusicTheme {
    pub dark: bool,

    // 5-step Surface Container Hierarchy
    pub surface: Color32,
    pub surface_container_lowest: Color32,
    pub surface_container_low: Color32,
    pub surface_container: Color32,
    pub surface_container_high: Color32,
    pub surface_container_highest: Color32,

    // Typography & Outlines
    pub on_surface: Color32,
    pub on_surface_variant: Color32,
    pub outline: Color32,
    pub outline_variant: Color32,

    // Primary / Secondary / Tertiary Semantic Containers
    pub primary: Color32,
    pub on_primary: Color32,
    pub primary_container: Color32,
    pub on_primary_container: Color32,

    pub secondary: Color32,
    pub on_secondary: Color32,
    pub secondary_container: Color32,
    pub on_secondary_container: Color32,

    pub tertiary: Color32,
    pub on_tertiary: Color32,
    pub tertiary_container: Color32,
    pub on_tertiary_container: Color32,

    // Error & Inverse
    pub error: Color32,
    pub error_container: Color32,
    pub on_error_container: Color32,
    pub inverse_surface: Color32,
    pub inverse_on_surface: Color32,

    // Ambient gradient & multi-orb mesh colors for Now Playing / Lyrics Stage
    pub ambient_top: Color32,
    pub ambient_mid: Color32,
    pub ambient_bottom: Color32,
    pub ambient_orb_a: Color32,
    pub ambient_orb_b: Color32,

    // Harmonized domain accents
    pub heart: Color32,
    pub local_green: Color32,
    pub cloud_orange: Color32,
    pub netease_red: Color32,
    pub qq_green: Color32,
}

impl BusicTheme {
    /// Constructs a 100% pure Material Design 3 theme directly from Android 14+'s native
    /// Monet wallpaper dynamic color scheme (`android.R.color.system_*`).
    pub fn from_system_scheme(
        sys: SystemMd3Scheme,
        dark: bool,
        ambient_seed_rgb: Option<[u8; 3]>,
    ) -> Self {
        let primary = rgb_u32(sys.primary);
        let tertiary = rgb_u32(sys.tertiary);
        let seed_rgb = ambient_seed_rgb.unwrap_or([primary.r(), primary.g(), primary.b()]);
        let (ambient_top, ambient_mid, ambient_bottom, ambient_orb_a, ambient_orb_b) =
            compute_ambient_orbs(seed_rgb, Some([tertiary.r(), tertiary.g(), tertiary.b()]));

        Self {
            dark,
            surface: rgb_u32(sys.surface),
            surface_container_lowest: rgb_u32(sys.surface_container_lowest),
            surface_container_low: rgb_u32(sys.surface_container_low),
            surface_container: rgb_u32(sys.surface_container),
            surface_container_high: rgb_u32(sys.surface_container_high),
            surface_container_highest: rgb_u32(sys.surface_container_highest),

            on_surface: rgb_u32(sys.on_surface),
            on_surface_variant: rgb_u32(sys.on_surface_variant),
            outline: rgb_u32(sys.outline),
            outline_variant: rgb_u32(sys.outline_variant),

            primary,
            on_primary: rgb_u32(sys.on_primary),
            primary_container: rgb_u32(sys.primary_container),
            on_primary_container: rgb_u32(sys.on_primary_container),

            secondary: rgb_u32(sys.secondary),
            on_secondary: rgb_u32(sys.on_secondary),
            secondary_container: rgb_u32(sys.secondary_container),
            on_secondary_container: rgb_u32(sys.on_secondary_container),

            tertiary,
            on_tertiary: rgb_u32(sys.on_tertiary),
            tertiary_container: rgb_u32(sys.tertiary_container),
            on_tertiary_container: rgb_u32(sys.on_tertiary_container),

            error: rgb_u32(sys.error),
            error_container: rgb_u32(sys.error_container),
            on_error_container: rgb_u32(sys.on_error_container),
            inverse_surface: rgb_u32(sys.inverse_surface),
            inverse_on_surface: rgb_u32(sys.inverse_on_surface),

            ambient_top,
            ambient_mid,
            ambient_bottom,
            ambient_orb_a,
            ambient_orb_b,

            heart: if dark {
                Color32::from_rgb(242, 139, 168)
            } else {
                Color32::from_rgb(196, 58, 96)
            },
            local_green: if dark {
                Color32::from_rgb(129, 201, 149)
            } else {
                Color32::from_rgb(30, 126, 76)
            },
            cloud_orange: if dark {
                Color32::from_rgb(244, 184, 118)
            } else {
                Color32::from_rgb(176, 102, 24)
            },
            netease_red: if dark {
                Color32::from_rgb(242, 139, 130)
            } else {
                Color32::from_rgb(186, 42, 54)
            },
            qq_green: if dark {
                Color32::from_rgb(118, 208, 158)
            } else {
                Color32::from_rgb(28, 138, 92)
            },
        }
    }

    /// Generates a pure Material Design 3 Tonal Spot color scheme from any RGB seed color,
    /// calibrated to official MD3 tone roles (P40/P80/P90/P30, S40/S90, T40/T90, N98..N90 / N6..N22).
    pub fn from_seed_rgb(seed_rgb: [u8; 3], dark: bool) -> Self {
        let (_seed_l, seed_c, seed_h) = rgb_to_oklch(seed_rgb);
        let hue = if seed_c < 0.022 { 255.0 } else { seed_h };
        // Authentic MD3 Tonal Spot restrained chroma (Primary ~36-48 HCT, Secondary ~16, Tertiary ~24)
        let primary_c = seed_c.clamp(0.088, 0.128);
        let secondary_c = 0.034;
        let tertiary_h = (hue + 60.0) % 360.0;
        let tertiary_c = (primary_c * 0.68).clamp(0.062, 0.092);
        let neutral_c = 0.008;
        let neutral_var_c = 0.015;

        let (ambient_top, ambient_mid, ambient_bottom, ambient_orb_a, ambient_orb_b) =
            compute_ambient_orbs(seed_rgb, None);

        if dark {
            Self {
                dark: true,
                surface: oklch_to_rgb(0.165, neutral_c, hue),
                surface_container_lowest: oklch_to_rgb(0.125, neutral_c, hue),
                surface_container_low: oklch_to_rgb(0.210, neutral_c * 1.15, hue),
                surface_container: oklch_to_rgb(0.238, neutral_c * 1.25, hue),
                surface_container_high: oklch_to_rgb(0.282, neutral_c * 1.4, hue),
                surface_container_highest: oklch_to_rgb(0.326, neutral_c * 1.55, hue),

                on_surface: oklch_to_rgb(0.912, neutral_c, hue),
                on_surface_variant: oklch_to_rgb(0.822, neutral_var_c, hue),
                outline: oklch_to_rgb(0.650, neutral_var_c, hue),
                outline_variant: oklch_to_rgb(0.395, neutral_var_c, hue),

                primary: oklch_to_rgb(0.825, (primary_c * 0.74).clamp(0.070, 0.105), hue),
                on_primary: oklch_to_rgb(0.310, (primary_c * 0.68).min(0.088), hue),
                primary_container: oklch_to_rgb(0.395, (primary_c * 0.72).clamp(0.068, 0.100), hue),
                on_primary_container: oklch_to_rgb(0.912, (primary_c * 0.42).min(0.055), hue),

                secondary: oklch_to_rgb(0.820, secondary_c * 1.05, hue),
                on_secondary: oklch_to_rgb(0.315, secondary_c, hue),
                secondary_container: oklch_to_rgb(0.365, secondary_c * 1.05, hue),
                on_secondary_container: oklch_to_rgb(0.905, secondary_c * 0.85, hue),

                tertiary: oklch_to_rgb(0.830, (tertiary_c * 0.76).clamp(0.055, 0.082), tertiary_h),
                on_tertiary: oklch_to_rgb(0.320, (tertiary_c * 0.68).min(0.072), tertiary_h),
                tertiary_container: oklch_to_rgb(
                    0.395,
                    (tertiary_c * 0.72).clamp(0.052, 0.078),
                    tertiary_h,
                ),
                on_tertiary_container: oklch_to_rgb(
                    0.908,
                    (tertiary_c * 0.46).min(0.055),
                    tertiary_h,
                ),

                error: Color32::from_rgb(255, 180, 171),
                error_container: Color32::from_rgb(147, 0, 10),
                on_error_container: Color32::from_rgb(255, 218, 214),
                inverse_surface: oklch_to_rgb(0.912, neutral_c, hue),
                inverse_on_surface: oklch_to_rgb(0.295, neutral_c, hue),

                ambient_top,
                ambient_mid,
                ambient_bottom,
                ambient_orb_a,
                ambient_orb_b,

                heart: Color32::from_rgb(242, 139, 168),
                local_green: Color32::from_rgb(129, 201, 149),
                cloud_orange: Color32::from_rgb(244, 184, 118),
                netease_red: Color32::from_rgb(242, 139, 130),
                qq_green: Color32::from_rgb(118, 208, 158),
            }
        } else {
            Self {
                dark: false,
                surface: oklch_to_rgb(0.985, neutral_c * 0.75, hue),
                surface_container_lowest: Color32::WHITE,
                surface_container_low: oklch_to_rgb(0.964, neutral_c * 1.0, hue),
                surface_container: oklch_to_rgb(0.946, neutral_c * 1.2, hue),
                surface_container_high: oklch_to_rgb(0.928, neutral_c * 1.4, hue),
                surface_container_highest: oklch_to_rgb(0.910, neutral_c * 1.6, hue),

                on_surface: oklch_to_rgb(0.220, neutral_c * 1.15, hue),
                on_surface_variant: oklch_to_rgb(0.420, neutral_var_c, hue),
                outline: oklch_to_rgb(0.568, neutral_var_c, hue),
                outline_variant: oklch_to_rgb(0.825, neutral_var_c, hue),

                primary: oklch_to_rgb(0.495, primary_c, hue),
                on_primary: Color32::WHITE,
                primary_container: oklch_to_rgb(0.895, (primary_c * 0.52).clamp(0.045, 0.072), hue),
                on_primary_container: oklch_to_rgb(0.275, (primary_c * 0.72).min(0.105), hue),

                secondary: oklch_to_rgb(0.485, secondary_c, hue),
                on_secondary: Color32::WHITE,
                secondary_container: oklch_to_rgb(0.908, secondary_c * 0.88, hue),
                on_secondary_container: oklch_to_rgb(0.285, secondary_c * 0.95, hue),

                tertiary: oklch_to_rgb(0.495, tertiary_c, tertiary_h),
                on_tertiary: Color32::WHITE,
                tertiary_container: oklch_to_rgb(
                    0.892,
                    (tertiary_c * 0.68).clamp(0.044, 0.068),
                    tertiary_h,
                ),
                on_tertiary_container: oklch_to_rgb(
                    0.295,
                    (tertiary_c * 0.78).min(0.080),
                    tertiary_h,
                ),

                error: Color32::from_rgb(186, 26, 26),
                error_container: Color32::from_rgb(255, 218, 214),
                on_error_container: Color32::from_rgb(65, 0, 2),
                inverse_surface: oklch_to_rgb(0.295, neutral_c, hue),
                inverse_on_surface: oklch_to_rgb(0.955, neutral_c * 0.75, hue),

                ambient_top,
                ambient_mid,
                ambient_bottom,
                ambient_orb_a,
                ambient_orb_b,

                heart: Color32::from_rgb(196, 58, 96),
                local_green: Color32::from_rgb(30, 126, 76),
                cloud_orange: Color32::from_rgb(176, 102, 24),
                netease_red: Color32::from_rgb(186, 42, 54),
                qq_green: Color32::from_rgb(28, 138, 92),
            }
        }
    }

    pub fn for_mode(dark: bool) -> Self {
        Self::from_seed_rgb([65, 95, 145], dark)
    }

    pub fn lerp(&self, other: &Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        if t >= 0.995 {
            return *other;
        }
        Self {
            dark: other.dark,
            surface: lerp_c32(self.surface, other.surface, t),
            surface_container_lowest: lerp_c32(
                self.surface_container_lowest,
                other.surface_container_lowest,
                t,
            ),
            surface_container_low: lerp_c32(
                self.surface_container_low,
                other.surface_container_low,
                t,
            ),
            surface_container: lerp_c32(self.surface_container, other.surface_container, t),
            surface_container_high: lerp_c32(
                self.surface_container_high,
                other.surface_container_high,
                t,
            ),
            surface_container_highest: lerp_c32(
                self.surface_container_highest,
                other.surface_container_highest,
                t,
            ),
            on_surface: lerp_c32(self.on_surface, other.on_surface, t),
            on_surface_variant: lerp_c32(self.on_surface_variant, other.on_surface_variant, t),
            outline: lerp_c32(self.outline, other.outline, t),
            outline_variant: lerp_c32(self.outline_variant, other.outline_variant, t),
            primary: lerp_c32(self.primary, other.primary, t),
            on_primary: lerp_c32(self.on_primary, other.on_primary, t),
            primary_container: lerp_c32(self.primary_container, other.primary_container, t),
            on_primary_container: lerp_c32(
                self.on_primary_container,
                other.on_primary_container,
                t,
            ),
            secondary: lerp_c32(self.secondary, other.secondary, t),
            on_secondary: lerp_c32(self.on_secondary, other.on_secondary, t),
            secondary_container: lerp_c32(self.secondary_container, other.secondary_container, t),
            on_secondary_container: lerp_c32(
                self.on_secondary_container,
                other.on_secondary_container,
                t,
            ),
            tertiary: lerp_c32(self.tertiary, other.tertiary, t),
            on_tertiary: lerp_c32(self.on_tertiary, other.on_tertiary, t),
            tertiary_container: lerp_c32(self.tertiary_container, other.tertiary_container, t),
            on_tertiary_container: lerp_c32(
                self.on_tertiary_container,
                other.on_tertiary_container,
                t,
            ),
            error: lerp_c32(self.error, other.error, t),
            error_container: lerp_c32(self.error_container, other.error_container, t),
            on_error_container: lerp_c32(self.on_error_container, other.on_error_container, t),
            inverse_surface: lerp_c32(self.inverse_surface, other.inverse_surface, t),
            inverse_on_surface: lerp_c32(self.inverse_on_surface, other.inverse_on_surface, t),
            ambient_top: lerp_c32(self.ambient_top, other.ambient_top, t),
            ambient_mid: lerp_c32(self.ambient_mid, other.ambient_mid, t),
            ambient_bottom: lerp_c32(self.ambient_bottom, other.ambient_bottom, t),
            ambient_orb_a: lerp_c32(self.ambient_orb_a, other.ambient_orb_a, t),
            ambient_orb_b: lerp_c32(self.ambient_orb_b, other.ambient_orb_b, t),
            heart: lerp_c32(self.heart, other.heart, t),
            local_green: lerp_c32(self.local_green, other.local_green, t),
            cloud_orange: lerp_c32(self.cloud_orange, other.cloud_orange, t),
            netease_red: lerp_c32(self.netease_red, other.netease_red, t),
            qq_green: lerp_c32(self.qq_green, other.qq_green, t),
        }
    }

    /// Returns adaptive ink, glass pill, accent, and popover colors for Now Playing & Lyrics
    /// Stage so Light Mode renders crisp dark ink over luminous pastel fluid and Dark Mode
    /// renders luminous white ink over deep velvet fluid.
    pub fn stage_colors(&self) -> StageColors {
        if self.dark {
            StageColors {
                dark: true,
                ink: Color32::WHITE,
                pill_bg: Color32::from_rgba_unmultiplied(255, 255, 255, 28),
                pill_bg_strong: Color32::from_rgba_unmultiplied(255, 255, 255, 36),
                pill_hover: Color32::from_rgba_unmultiplied(255, 255, 255, 20),
                seg_thumb_bg: Color32::WHITE,
                seg_thumb_fg: Color32::from_rgb(18, 22, 34),
                handle: Color32::from_rgba_unmultiplied(255, 255, 255, 76),
                accent: self.primary,
                on_accent: self.on_primary,
                wave_unplayed: Color32::from_rgba_unmultiplied(255, 255, 255, 58),
                hairline: Color32::from_rgba_unmultiplied(255, 255, 255, 38),
                popover_bg: Color32::from_rgb(28, 32, 42),
                popover_icon_bg: Color32::from_rgba_unmultiplied(255, 255, 255, 24),
            }
        } else {
            let ink = Color32::from_rgb(20, 24, 34);
            StageColors {
                dark: false,
                ink,
                pill_bg: Color32::from_rgba_unmultiplied(20, 24, 34, 20),
                pill_bg_strong: Color32::from_rgba_unmultiplied(20, 24, 34, 28),
                pill_hover: Color32::from_rgba_unmultiplied(20, 24, 34, 16),
                seg_thumb_bg: Color32::from_rgba_unmultiplied(255, 255, 255, 238),
                seg_thumb_fg: ink,
                handle: Color32::from_rgba_unmultiplied(20, 24, 34, 58),
                accent: self.primary,
                on_accent: self.on_primary,
                wave_unplayed: Color32::from_rgba_unmultiplied(20, 24, 34, 46),
                hairline: Color32::from_rgba_unmultiplied(20, 24, 34, 36),
                popover_bg: self.surface_container_high,
                popover_icon_bg: Color32::from_rgba_unmultiplied(20, 24, 34, 16),
            }
        }
    }

    pub fn apply_to_egui(&self, ctx: &Context) {
        let mut visuals = if self.dark {
            Visuals::dark()
        } else {
            Visuals::light()
        };
        visuals.panel_fill = self.surface;
        visuals.window_fill = self.surface_container_low;
        visuals.extreme_bg_color = self.surface_container_highest;
        visuals.faint_bg_color = self.surface_container;
        visuals.override_text_color = Some(self.on_surface);
        visuals.selection.bg_fill = self.primary_container;
        visuals.selection.stroke = Stroke::new(1.5, self.primary);

        visuals.widgets.noninteractive.bg_fill = self.surface_container_low;
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, self.on_surface);
        visuals.widgets.noninteractive.corner_radius = CornerRadius::same(18);
        visuals.widgets.noninteractive.bg_stroke = Stroke::NONE;

        visuals.widgets.inactive.bg_fill = self.surface_container_high;
        visuals.widgets.inactive.weak_bg_fill = self.surface_container_high;
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, self.on_surface);
        visuals.widgets.inactive.corner_radius = CornerRadius::same(18);
        visuals.widgets.inactive.bg_stroke = Stroke::NONE;

        visuals.widgets.hovered.bg_fill = self.secondary_container;
        visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, self.on_secondary_container);
        visuals.widgets.hovered.corner_radius = CornerRadius::same(18);
        visuals.widgets.hovered.bg_stroke = Stroke::NONE;

        visuals.widgets.active.bg_fill = self.primary;
        visuals.widgets.active.fg_stroke = Stroke::new(1.5, self.on_primary);
        visuals.widgets.active.corner_radius = CornerRadius::same(18);

        let mut style = Style::default();
        style.visuals = visuals;
        style.spacing.item_spacing = egui::vec2(10.0, 10.0);
        style.spacing.button_padding = egui::vec2(16.0, 10.0);
        style.spacing.interact_size = egui::vec2(42.0, 40.0);
        style.spacing.scroll = egui::style::ScrollStyle::floating();

        let target_theme = if self.dark {
            egui::Theme::Dark
        } else {
            egui::Theme::Light
        };
        ctx.set_theme(target_theme);
        ctx.set_style_of(target_theme, style);
    }
}

#[inline]
fn rgb_u32(rgb: u32) -> Color32 {
    Color32::from_rgb(
        ((rgb >> 16) & 0xFF) as u8,
        ((rgb >> 8) & 0xFF) as u8,
        (rgb & 0xFF) as u8,
    )
}

fn compute_ambient_orbs(
    primary_rgb: [u8; 3],
    tertiary_rgb: Option<[u8; 3]>,
) -> (Color32, Color32, Color32, Color32, Color32) {
    let (_l, seed_c, seed_h) = rgb_to_oklch(primary_rgb);
    let hue = if seed_c < 0.022 { 255.0 } else { seed_h };
    let p_c = seed_c.clamp(0.088, 0.165);
    let (t_h, t_c) = if let Some(tr) = tertiary_rgb {
        let (_, tc, th) = rgb_to_oklch(tr);
        (
            if tc < 0.02 { (hue + 60.0) % 360.0 } else { th },
            tc.clamp(0.065, 0.145),
        )
    } else {
        ((hue + 60.0) % 360.0, (p_c * 0.78).clamp(0.065, 0.140))
    };

    let top = oklch_to_rgb(0.27, (p_c * 0.68).min(0.13), hue);
    let mid = oklch_to_rgb(0.185, (t_c * 0.45).min(0.09), (hue + 22.0) % 360.0);
    let bottom = oklch_to_rgb(0.11, 0.014, hue);
    let orb_a = oklch_to_rgb(0.45, (p_c * 0.90).min(0.17), hue);
    let orb_b = oklch_to_rgb(0.39, (t_c * 0.85).min(0.15), t_h);
    (top, mid, bottom, orb_a, orb_b)
}

fn step_u8(a: u8, b: u8, t: f32) -> u8 {
    let diff = b as f32 - a as f32;
    if diff.abs() <= 1.0 {
        return b;
    }
    let next = (a as f32 + diff * t).round() as i32;
    if next == a as i32 {
        (a as i32 + diff.signum() as i32).clamp(0, 255) as u8
    } else {
        next.clamp(0, 255) as u8
    }
}

fn lerp_c32(a: Color32, b: Color32, t: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(
        step_u8(a.r(), b.r(), t),
        step_u8(a.g(), b.g(), t),
        step_u8(a.b(), b.b(), t),
        step_u8(a.a(), b.a(), t),
    )
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

fn rgb_to_oklch(rgb: [u8; 3]) -> (f32, f32, f32) {
    let r = srgb_to_linear(rgb[0] as f32 / 255.0);
    let g = srgb_to_linear(rgb[1] as f32 / 255.0);
    let b = srgb_to_linear(rgb[2] as f32 / 255.0);

    let l = (0.41222147 * r + 0.53633254 * g + 0.05144599 * b).cbrt();
    let m = (0.21190350 * r + 0.68069955 * g + 0.10739696 * b).cbrt();
    let s = (0.08830246 * r + 0.28171884 * g + 0.62997870 * b).cbrt();

    let ok_l = 0.21045426 * l + 0.79361779 * m - 0.00407205 * s;
    let ok_a = 1.97799850 * l - 2.42859220 * m + 0.45059371 * s;
    let ok_b = 0.02590404 * l + 0.78277177 * m - 0.80867577 * s;

    let c = (ok_a * ok_a + ok_b * ok_b).sqrt();
    let h = ok_b.atan2(ok_a).to_degrees().rem_euclid(360.0);
    (ok_l, c, h)
}

fn oklch_to_rgb(l: f32, c: f32, h_deg: f32) -> Color32 {
    let h = h_deg.to_radians();
    let mut cur_c = c.max(0.0);
    for _ in 0..8 {
        let a = cur_c * h.cos();
        let b = cur_c * h.sin();

        let l_ = l + 0.39633778 * a + 0.21580376 * b;
        let m_ = l - 0.10556135 * a - 0.06385417 * b;
        let s_ = l - 0.08948418 * a - 1.29148555 * b;

        let l3 = l_ * l_ * l_;
        let m3 = m_ * m_ * m_;
        let s3 = s_ * s_ * s_;

        let r = 4.07674166 * l3 - 3.30771159 * m3 + 0.23096993 * s3;
        let g = -1.26843800 * l3 + 2.60975740 * m3 - 0.34131940 * s3;
        let bl = -0.00419609 * l3 - 0.70341861 * m3 + 1.70761470 * s3;

        if (-0.005..=1.005).contains(&r)
            && (-0.005..=1.005).contains(&g)
            && (-0.005..=1.005).contains(&bl)
        {
            return Color32::from_rgb(
                (linear_to_srgb(r) * 255.0).round() as u8,
                (linear_to_srgb(g) * 255.0).round() as u8,
                (linear_to_srgb(bl) * 255.0).round() as u8,
            );
        }
        cur_c *= 0.82;
    }

    let a = cur_c * h.cos();
    let b = cur_c * h.sin();
    let l_ = l + 0.39633778 * a + 0.21580376 * b;
    let m_ = l - 0.10556135 * a - 0.06385417 * b;
    let s_ = l - 0.08948418 * a - 1.29148555 * b;
    let (l3, m3, s3) = (l_ * l_ * l_, m_ * m_ * m_, s_ * s_ * s_);
    let r = 4.07674166 * l3 - 3.30771159 * m3 + 0.23096993 * s3;
    let g = -1.26843800 * l3 + 2.60975740 * m3 - 0.34131940 * s3;
    let bl = -0.00419609 * l3 - 0.70341861 * m3 + 1.70761470 * s3;
    Color32::from_rgb(
        (linear_to_srgb(r) * 255.0).round() as u8,
        (linear_to_srgb(g) * 255.0).round() as u8,
        (linear_to_srgb(bl) * 255.0).round() as u8,
    )
}

fn load_font_entry(path: &str, index: u32) -> Option<Arc<FontData>> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.is_empty() {
        return None;
    }
    let mut data = FontData::from_owned(bytes);
    data.index = index;
    Some(Arc::new(data))
}

/// Installs Regular, Medium, and Bold font families (preferring Simplified Chinese `zh-Hans`
/// faces and static Bold/SemiBold Latin & CJK faces where available).
pub fn install_system_cjk_fonts(ctx: &Context) {
    let mut fonts = FontDefinitions::default();

    #[cfg(target_os = "android")]
    let regular_cjk: &[(&str, u32)] = &[
        ("/system/fonts/SysSans-Hans-Regular.ttf", 0),
        ("/system/fonts/MiSans-Regular.ttf", 0),
        ("/system/fonts/HarmonyOS_Sans_SC_Regular.ttf", 0),
        ("/system/fonts/NotoSansCJK-Regular.ttc", 2), // index 2 = Simplified Chinese (SC)
        ("/system/fonts/NotoSansSC-Regular.otf", 0),
        ("/system/fonts/DroidSansFallback.ttf", 0),
    ];
    #[cfg(target_os = "android")]
    let bold_cjk: &[(&str, u32)] = &[
        ("/system/fonts/MiSans-Bold.ttf", 0),
        ("/system/fonts/MiSans-Demibold.ttf", 0),
        ("/system/fonts/HarmonyOS_Sans_SC_Bold.ttf", 0),
        ("/system/fonts/NotoSansSC-Bold.otf", 0),
    ];
    #[cfg(target_os = "android")]
    let bold_latin: &[(&str, u32)] = &[
        ("/system/fonts/SourceSansPro-Bold.ttf", 0),
        ("/system/fonts/Roboto-Bold.ttf", 0),
    ];
    #[cfg(target_os = "android")]
    let medium_latin: &[(&str, u32)] = &[
        ("/system/fonts/SourceSansPro-SemiBold.ttf", 0),
        ("/system/fonts/Roboto-Medium.ttf", 0),
    ];

    #[cfg(target_os = "windows")]
    let regular_cjk: &[(&str, u32)] = &[
        ("C:\\Windows\\Fonts\\msyh.ttc", 0),
        ("C:\\Windows\\Fonts\\msyh.ttf", 0),
        ("C:\\Windows\\Fonts\\simhei.ttf", 0),
    ];
    #[cfg(target_os = "windows")]
    let bold_cjk: &[(&str, u32)] = &[
        ("C:\\Windows\\Fonts\\msyhbd.ttc", 0),
        ("C:\\Windows\\Fonts\\msyhbd.ttf", 0),
    ];
    #[cfg(target_os = "windows")]
    let bold_latin: &[(&str, u32)] = &[("C:\\Windows\\Fonts\\segoeuib.ttf", 0)];
    #[cfg(target_os = "windows")]
    let medium_latin: &[(&str, u32)] = &[("C:\\Windows\\Fonts\\seguisb.ttf", 0)];

    #[cfg(not(any(target_os = "android", target_os = "windows")))]
    let regular_cjk: &[(&str, u32)] = &[
        ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 2),
        ("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc", 2),
        ("/System/Library/Fonts/PingFang.ttc", 0),
    ];
    #[cfg(not(any(target_os = "android", target_os = "windows")))]
    let bold_cjk: &[(&str, u32)] = &[
        ("/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc", 2),
        ("/usr/share/fonts/noto-cjk/NotoSansCJK-Bold.ttc", 2),
    ];
    #[cfg(not(any(target_os = "android", target_os = "windows")))]
    let bold_latin: &[(&str, u32)] = &[];
    #[cfg(not(any(target_os = "android", target_os = "windows")))]
    let medium_latin: &[(&str, u32)] = &[];

    let mut reg_cjk_name: Option<String> = None;
    for (idx, &(path, face_idx)) in regular_cjk.iter().enumerate() {
        if let Some(data) = load_font_entry(path, face_idx) {
            let name = format!("busic_reg_cjk_{idx}");
            fonts.font_data.insert(name.clone(), data);
            reg_cjk_name = Some(name);
            log::info!("Loaded regular CJK font: {path} (index {face_idx})");
            break;
        }
    }

    let mut bold_cjk_name: Option<String> = None;
    for (idx, &(path, face_idx)) in bold_cjk.iter().enumerate() {
        if let Some(data) = load_font_entry(path, face_idx) {
            let name = format!("busic_bold_cjk_{idx}");
            fonts.font_data.insert(name.clone(), data);
            bold_cjk_name = Some(name);
            HAS_NATIVE_BOLD_CJK.store(true, Ordering::Relaxed);
            log::info!("Loaded native bold CJK font: {path}");
            break;
        }
    }

    let mut bold_lat_name: Option<String> = None;
    for (idx, &(path, face_idx)) in bold_latin.iter().enumerate() {
        if let Some(data) = load_font_entry(path, face_idx) {
            let name = format!("busic_bold_lat_{idx}");
            fonts.font_data.insert(name.clone(), data);
            bold_lat_name = Some(name);
            log::info!("Loaded bold Latin font: {path}");
            break;
        }
    }

    let mut med_lat_name: Option<String> = None;
    for (idx, &(path, face_idx)) in medium_latin.iter().enumerate() {
        if let Some(data) = load_font_entry(path, face_idx) {
            let name = format!("busic_med_lat_{idx}");
            fonts.font_data.insert(name.clone(), data);
            med_lat_name = Some(name);
            break;
        }
    }

    // Wire Proportional (Regular) & Monospace
    if let Some(ref cjk) = reg_cjk_name {
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, cjk.clone());
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .push(cjk.clone());
    }

    // Build Bold family: Bold Latin -> Native Bold CJK -> Regular CJK -> Default fallbacks
    let mut bold_chain = Vec::new();
    if let Some(ref bl) = bold_lat_name {
        bold_chain.push(bl.clone());
    }
    if let Some(ref bc) = bold_cjk_name {
        bold_chain.push(bc.clone());
    }
    if let Some(ref rc) = reg_cjk_name {
        bold_chain.push(rc.clone());
    }
    if let Some(prop) = fonts.families.get(&FontFamily::Proportional) {
        for f in prop {
            if !bold_chain.contains(f) {
                bold_chain.push(f.clone());
            }
        }
    }
    fonts
        .families
        .insert(FontFamily::Name("bold".into()), bold_chain);

    // Build Medium family: SemiBold Latin -> Regular CJK -> Default fallbacks
    let mut med_chain = Vec::new();
    if let Some(ref ml) = med_lat_name {
        med_chain.push(ml.clone());
    } else if let Some(ref bl) = bold_lat_name {
        med_chain.push(bl.clone());
    }
    if let Some(ref rc) = reg_cjk_name {
        med_chain.push(rc.clone());
    }
    if let Some(prop) = fonts.families.get(&FontFamily::Proportional) {
        for f in prop {
            if !med_chain.contains(f) {
                med_chain.push(f.clone());
            }
        }
    }
    fonts
        .families
        .insert(FontFamily::Name("medium".into()), med_chain);

    ctx.set_fonts(fonts);
}
