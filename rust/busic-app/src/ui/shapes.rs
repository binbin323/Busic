use std::f32::consts::TAU;

use egui::{Color32, CornerRadius, Mesh, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};

use crate::ui::theme::{BusicTheme, FluidBackgroundPalette};

/// Paints a smooth, plump Material 3 Expressive organic scalloped / cookie polygon
/// using a high-resolution triangle-fan GPU mesh (18 vertices per lobe) with clean anti-aliasing.
pub fn paint_scallop(
    painter: &Painter,
    center: Pos2,
    r_outer: f32,
    r_inner: f32,
    lobes: usize,
    rotation_rad: f32,
    fill: Color32,
) {
    let lobes = lobes.max(3);
    let steps = lobes * 18;
    let r_mid = (r_outer + r_inner) * 0.5;
    let r_amp = (r_outer - r_inner) * 0.5;

    let mut mesh = Mesh::default();
    let mut ring = Vec::with_capacity(steps);
    mesh.colored_vertex(center, fill);

    for i in 0..steps {
        let t = i as f32 / steps as f32;
        let angle = t * TAU;
        // Slightly fuller lobe profile matching official M3E Soft Burst / Cookie shapes
        let raw = (lobes as f32 * angle).cos();
        let shaped = raw.signum() * raw.abs().powf(0.88);
        let r = r_mid + r_amp * shaped;
        let a = angle + rotation_rad;
        let p = pos2(center.x + a.cos() * r, center.y + a.sin() * r);
        mesh.colored_vertex(p, fill);
        ring.push(p);
    }

    for i in 0..steps {
        let cur = (i + 1) as u32;
        let next = if i + 1 == steps { 1 } else { (i + 2) as u32 };
        mesh.add_triangle(0, cur, next);
    }

    painter.add(Shape::mesh(mesh));
    painter.add(Shape::closed_line(ring, Stroke::new(0.9, fill)));
}

/// Multi-layer Gaussian-like soft elevation shadow (zero harsh offset bands).
pub fn paint_elevation_shadow(
    painter: &Painter,
    rect: Rect,
    radius: f32,
    elevation: f32,
    tint: Color32,
    dark: bool,
) {
    let base_alpha = if dark { 24.0 } else { 11.0 } * elevation.clamp(0.4, 2.0);
    let layers: [(f32, f32, f32); 5] = [
        (0.18, 0.5, 1.00),
        (0.38, 2.0, 0.78),
        (0.62, 4.2, 0.54),
        (0.90, 7.2, 0.34),
        (1.22, 11.0, 0.18),
    ];
    for (dy_mul, expand, a_mul) in layers {
        let dy = 8.5 * elevation * dy_mul;
        let ex = expand * elevation.sqrt();
        let alpha = (base_alpha * a_mul).round().clamp(1.0, 90.0) as u8;
        let sh = rect.translate(vec2(0.0, dy)).expand(ex);
        let r = (radius + ex).round().clamp(0.0, 255.0) as u8;
        painter.rect_filled(
            sh,
            CornerRadius::same(r),
            Color32::from_rgba_unmultiplied(tint.r(), tint.g(), tint.b(), alpha),
        );
    }
}

#[inline]
fn fluid_mesh_color_at(
    u: f32,
    v: f32,
    phase: f32,
    orbs: [(f32, f32); 4],
    palette: &FluidBackgroundPalette,
    alpha: f32,
) -> Color32 {
    // 2-layer trigonometric curl-inspired domain warp creates organic liquid currents & ribbons
    let wx =
        u + 0.16 * (v * 3.4 + phase * 0.72).sin() + 0.09 * ((u + v) * 4.8 - phase * 0.48).cos();
    let wy =
        v + 0.14 * (u * 3.2 - phase * 0.62).cos() + 0.08 * ((u - v) * 4.2 + phase * 0.41).sin();

    // 4 swirling Gaussian fluid pigment pools with crisp color separation (prevents muddy center mixing)
    let d0 = (wx - orbs[0].0).powi(2) * 1.85 + (wy - orbs[0].1).powi(2) * 2.35;
    let d1 = (wx - orbs[1].0).powi(2) * 1.75 + (wy - orbs[1].1).powi(2) * 2.15;
    let d2 = (wx - orbs[2].0).powi(2) * 1.80 + (wy - orbs[2].1).powi(2) * 2.20;
    let d3 = (wx - orbs[3].0).powi(2) * 1.90 + (wy - orbs[3].1).powi(2) * 2.30;

    let raw0 = (-d0 / 0.27).exp() * 1.24;
    let raw1 = (-d1 / 0.29).exp() * 1.18;
    let raw2 = (-d2 / 0.30).exp() * 1.10;
    let raw3 = (-d3 / 0.28).exp() * 1.04;

    // Power-weighted pigment mixing preserves distinct multi-color ribbons instead of averaging to gray
    let w0 = raw0 * raw0;
    let w1 = raw1 * raw1;
    let w2 = raw2 * raw2;
    let w3 = raw3 * raw3;

    let sum_w = w0 + w1 + w2 + w3;
    let sum_raw = raw0 + raw1 + raw2 + raw3;
    let mixed = if sum_w > 1e-5 {
        let inv = 1.0 / sum_w;
        let b0 = palette.blobs[0];
        let b1 = palette.blobs[1];
        let b2 = palette.blobs[2];
        let b3 = palette.blobs[3];
        let pr =
            (b0.r() as f32 * w0 + b1.r() as f32 * w1 + b2.r() as f32 * w2 + b3.r() as f32 * w3)
                * inv;
        let pg =
            (b0.g() as f32 * w0 + b1.g() as f32 * w1 + b2.g() as f32 * w2 + b3.g() as f32 * w3)
                * inv;
        let pb =
            (b0.b() as f32 * w0 + b1.b() as f32 * w1 + b2.b() as f32 * w2 + b3.b() as f32 * w3)
                * inv;
        let pigment = Color32::from_rgb(
            pr.round().clamp(0.0, 255.0) as u8,
            pg.round().clamp(0.0, 255.0) as u8,
            pb.round().clamp(0.0, 255.0) as u8,
        );
        let cov = (1.0 - (-sum_raw * 1.18).exp()).clamp(0.0, 0.94);
        lerp_c32(palette.base, pigment, cov)
    } else {
        palette.base
    };

    // Subtle cinema vignette anchoring bottom playback controls & top status icons for crisp legibility
    let bot_dim = ((v - 0.76) / 0.24).clamp(0.0, 1.0).powi(2) * 0.22;
    let top_dim = ((0.08 - v) / 0.08).clamp(0.0, 1.0).powi(2) * 0.10;
    let edge_dim = (bot_dim + top_dim).clamp(0.0, 0.30);
    let c = lerp_c32(mixed, palette.base, edge_dim);

    if alpha >= 0.995 {
        c
    } else {
        Color32::from_rgba_unmultiplied(
            c.r(),
            c.g(),
            c.b(),
            (c.a() as f32 * alpha.clamp(0.0, 1.0)).round() as u8,
        )
    }
}

/// Renders a living, domain-warped 5-color fluid gradient mesh extracted from the current track's
/// album cover for Now Playing and Lyrics Stage.
pub fn paint_fluid_mesh(
    painter: &Painter,
    rect: Rect,
    palette: &FluidBackgroundPalette,
    phase: f32,
) {
    paint_fluid_mesh_rounded(painter, rect, 0.0, 1.0, palette, phase);
}

/// Same as `paint_fluid_mesh`, strictly bounded inside a rounded rectangle (`corner_radius > 0`
/// builds a true rounded-corner scanline mesh for seamless Mini-Player <-> Now Playing morphing).
pub fn paint_fluid_mesh_rounded(
    painter: &Painter,
    rect: Rect,
    corner_radius: f32,
    alpha: f32,
    palette: &FluidBackgroundPalette,
    phase: f32,
) {
    let alpha = alpha.clamp(0.0, 1.0);
    if alpha <= 0.005 || rect.width() <= 1.0 || rect.height() <= 1.0 {
        return;
    }

    let orbs = [
        (
            0.24 + 0.24 * (phase * 0.61).sin(),
            0.20 + 0.14 * (phase * 0.47).cos(),
        ),
        (
            0.78 + 0.20 * (phase * 0.53 + 1.6).cos(),
            0.30 + 0.18 * (phase * 0.43 + 0.9).sin(),
        ),
        (
            0.30 + 0.24 * (phase * 0.49 + 3.1).cos(),
            0.64 + 0.16 * (phase * 0.39 + 2.2).sin(),
        ),
        (
            0.74 + 0.22 * (phase * 0.57 + 4.5).sin(),
            0.74 + 0.14 * (phase * 0.45 + 3.4).cos(),
        ),
    ];

    let w = rect.width();
    let h = rect.height();
    let r = corner_radius.clamp(0.0, (w * 0.5).min(h * 0.5));
    let cols = 18usize;

    let mut y_samples: Vec<f32> = Vec::with_capacity(32);
    if r <= 0.5 {
        let rows = 26usize;
        for iy in 0..=rows {
            y_samples.push(rect.top() + (iy as f32 / rows as f32) * h);
        }
    } else {
        let arc_steps = 6usize;
        for k in 0..=arc_steps {
            let ang = (k as f32 / arc_steps as f32) * std::f32::consts::FRAC_PI_2;
            y_samples.push(rect.top() + r * (1.0 - ang.cos()));
        }
        let body_top = rect.top() + r;
        let body_bot = rect.bottom() - r;
        if body_bot > body_top + 1.0 {
            let mid_rows = 14usize;
            for m in 1..mid_rows {
                y_samples.push(body_top + (m as f32 / mid_rows as f32) * (body_bot - body_top));
            }
        }
        for k in 0..=arc_steps {
            let ang = (k as f32 / arc_steps as f32) * std::f32::consts::FRAC_PI_2;
            y_samples.push(rect.bottom() - r * (1.0 - ang.sin()));
        }
    }

    let mut mesh = Mesh::default();
    let stride = (cols + 1) as u32;
    let row_count = y_samples.len();

    for &y in &y_samples {
        let v = ((y - rect.top()) / h).clamp(0.0, 1.0);
        let inset = if r <= 0.5 {
            0.0
        } else {
            let dy_top = (rect.top() + r) - y;
            let dy_bot = y - (rect.bottom() - r);
            let dy = dy_top.max(dy_bot).max(0.0).min(r);
            if dy > 0.0 {
                (r - (r * r - dy * dy).max(0.0).sqrt()).max(0.0)
            } else {
                0.0
            }
        };
        let xl = (rect.left() + inset).min(rect.center().x);
        let xr = (rect.right() - inset).max(rect.center().x);
        let span = (xr - xl).max(0.0);

        for ix in 0..=cols {
            let frac = ix as f32 / cols as f32;
            let x = xl + frac * span;
            let u = ((x - rect.left()) / w).clamp(0.0, 1.0);
            let c = fluid_mesh_color_at(u, v, phase, orbs, palette, alpha);
            mesh.colored_vertex(pos2(x, y), c);
        }
    }

    for iy in 0..(row_count.saturating_sub(1)) as u32 {
        for ix in 0..cols as u32 {
            let tl = iy * stride + ix;
            let tr = tl + 1;
            let bl = (iy + 1) * stride + ix;
            let br = bl + 1;
            mesh.add_triangle(tl, tr, bl);
            mesh.add_triangle(tr, br, bl);
        }
    }
    painter.add(Shape::mesh(mesh));
}

#[inline]
fn ambient_mesh_color_at(
    u: f32,
    v: f32,
    orb1_x: f32,
    orb1_y: f32,
    orb2_x: f32,
    orb2_y: f32,
    theme: &BusicTheme,
    alpha: f32,
) -> Color32 {
    let base = if v < 0.5 {
        lerp_c32(theme.ambient_top, theme.ambient_mid, v * 2.0)
    } else {
        lerp_c32(theme.ambient_mid, theme.ambient_bottom, (v - 0.5) * 2.0)
    };
    let d1 = ((u - orb1_x).powi(2) * 1.15 + (v - orb1_y).powi(2) * 2.0).sqrt();
    let w1 = (1.0 - (d1 / 0.68).clamp(0.0, 1.0)).powi(2) * 0.44;
    let d2 = ((u - orb2_x).powi(2) * 1.15 + (v - orb2_y).powi(2) * 2.0).sqrt();
    let w2 = (1.0 - (d2 / 0.72).clamp(0.0, 1.0)).powi(2) * 0.34;
    let c = lerp_c32(base, theme.ambient_orb_a, w1);
    let c = lerp_c32(c, theme.ambient_orb_b, w2);
    if alpha >= 0.995 {
        c
    } else {
        Color32::from_rgba_unmultiplied(
            c.r(),
            c.g(),
            c.b(),
            (c.a() as f32 * alpha.clamp(0.0, 1.0)).round() as u8,
        )
    }
}

/// Renders a rich, softly drifting multi-orb organic ambient gradient mesh for
/// Now Playing and Lyrics Stage using pure GPU vertex interpolation (no custom shader needed).
pub fn paint_ambient_mesh(
    painter: &Painter,
    rect: Rect,
    theme: &BusicTheme,
    time_s: f32,
    playing: bool,
) {
    paint_ambient_mesh_rounded(painter, rect, 0.0, 1.0, theme, time_s, playing);
}

/// Renders the organic ambient gradient mesh strictly clipped inside a rounded rectangle
/// (`corner_radius > 0` builds a true rounded-corner scanline mesh so corners never bleed during
/// Mini-Player <-> Now Playing container transforms).
pub fn paint_ambient_mesh_rounded(
    painter: &Painter,
    rect: Rect,
    corner_radius: f32,
    alpha: f32,
    theme: &BusicTheme,
    time_s: f32,
    playing: bool,
) {
    let alpha = alpha.clamp(0.0, 1.0);
    if alpha <= 0.005 || rect.width() <= 1.0 || rect.height() <= 1.0 {
        return;
    }

    let t = if playing { time_s * 0.22 } else { 0.0 };
    let orb1_x = 0.22 + 0.14 * t.sin();
    let orb1_y = 0.18 + 0.08 * (t * 0.7).cos();
    let orb2_x = 0.80 + 0.12 * (t * 0.8 + 1.4).cos();
    let orb2_y = 0.44 + 0.10 * (t * 0.6 + 2.1).sin();

    let w = rect.width();
    let h = rect.height();
    let r = corner_radius.clamp(0.0, (w * 0.5).min(h * 0.5));
    let cols = 10usize;

    let mut y_samples: Vec<f32> = Vec::with_capacity(28);
    if r <= 0.5 {
        let rows = 14usize;
        for iy in 0..=rows {
            y_samples.push(rect.top() + (iy as f32 / rows as f32) * h);
        }
    } else {
        let arc_steps = 6usize;
        for k in 0..=arc_steps {
            let ang = (k as f32 / arc_steps as f32) * std::f32::consts::FRAC_PI_2;
            y_samples.push(rect.top() + r * (1.0 - ang.cos()));
        }
        let body_top = rect.top() + r;
        let body_bot = rect.bottom() - r;
        if body_bot > body_top + 1.0 {
            let mid_rows = 8usize;
            for m in 1..mid_rows {
                y_samples.push(body_top + (m as f32 / mid_rows as f32) * (body_bot - body_top));
            }
        }
        for k in 0..=arc_steps {
            let ang = (k as f32 / arc_steps as f32) * std::f32::consts::FRAC_PI_2;
            y_samples.push(rect.bottom() - r * (1.0 - ang.sin()));
        }
    }

    let mut mesh = Mesh::default();
    let stride = (cols + 1) as u32;
    let row_count = y_samples.len();

    for &y in &y_samples {
        let v = ((y - rect.top()) / h).clamp(0.0, 1.0);
        let inset = if r <= 0.5 {
            0.0
        } else {
            let dy_top = (rect.top() + r) - y;
            let dy_bot = y - (rect.bottom() - r);
            let dy = dy_top.max(dy_bot).max(0.0).min(r);
            if dy > 0.0 {
                (r - (r * r - dy * dy).max(0.0).sqrt()).max(0.0)
            } else {
                0.0
            }
        };
        let xl = (rect.left() + inset).min(rect.center().x);
        let xr = (rect.right() - inset).max(rect.center().x);
        let span = (xr - xl).max(0.0);

        for ix in 0..=cols {
            let frac = ix as f32 / cols as f32;
            let x = xl + frac * span;
            let u = ((x - rect.left()) / w).clamp(0.0, 1.0);
            let c = ambient_mesh_color_at(u, v, orb1_x, orb1_y, orb2_x, orb2_y, theme, alpha);
            mesh.colored_vertex(pos2(x, y), c);
        }
    }

    for iy in 0..(row_count.saturating_sub(1)) as u32 {
        for ix in 0..cols as u32 {
            let tl = iy * stride + ix;
            let tr = tl + 1;
            let bl = (iy + 1) * stride + ix;
            let br = bl + 1;
            mesh.add_triangle(tl, tr, bl);
            mesh.add_triangle(tr, br, bl);
        }
    }
    painter.add(Shape::mesh(mesh));
}

/// Paints a soft, breathing Material 3 Expressive top ambient aura mesh for the Home screen
/// that blends drifting `primary_container` and `tertiary_container` orbs seamlessly into `surface`.
pub fn paint_home_ambient_aura(
    painter: &Painter,
    rect: Rect,
    theme: &BusicTheme,
    phase: f32,
    scroll_fade: f32,
) {
    let fade = scroll_fade.clamp(0.0, 1.0);
    if fade <= 0.01 {
        return;
    }
    let cols = 10usize;
    let rows = 8usize;

    let orb1_x = 0.22 + 0.16 * phase.sin();
    let orb1_y = 0.24 + 0.10 * (phase * 0.72).cos();
    let orb2_x = 0.80 + 0.14 * (phase * 0.85 + 1.6).cos();
    let orb2_y = 0.36 + 0.12 * (phase * 0.65 + 2.4).sin();

    let w1_max = if theme.dark { 0.22 } else { 0.28 } * fade;
    let w2_max = if theme.dark { 0.12 } else { 0.18 } * fade;
    // On Android 15 Expressive dark palettes `tertiary_container` can be a bright pastel accent;
    // keep the dark-mode ambient wash subtle by falling back to `secondary_container` if bright.
    let orb2_tint = if theme.dark {
        let tc = theme.tertiary_container;
        let luma =
            (0.2126 * tc.r() as f32 + 0.7152 * tc.g() as f32 + 0.0722 * tc.b() as f32) / 255.0;
        if luma > 0.48 {
            theme.secondary_container
        } else {
            tc
        }
    } else {
        theme.tertiary_container
    };

    let mut mesh = Mesh::default();
    for iy in 0..=rows {
        let v = iy as f32 / rows as f32;
        let y = rect.top() + v * rect.height();
        // Smooth vertical falloff to 0 at bottom edge so there is never a visible seam
        let v_fade = (1.0 - v).powf(1.65);
        for ix in 0..=cols {
            let u = ix as f32 / cols as f32;
            let x = rect.left() + u * rect.width();

            let d1 = ((u - orb1_x).powi(2) * 1.15 + (v - orb1_y).powi(2) * 1.55).sqrt();
            let w1 = (1.0 - (d1 / 0.76).clamp(0.0, 1.0)).powi(2) * w1_max * v_fade;

            let d2 = ((u - orb2_x).powi(2) * 1.15 + (v - orb2_y).powi(2) * 1.55).sqrt();
            let w2 = (1.0 - (d2 / 0.78).clamp(0.0, 1.0)).powi(2) * w2_max * v_fade;

            let c = lerp_c32(theme.surface, theme.primary_container, w1);
            let c = lerp_c32(c, orb2_tint, w2);
            mesh.colored_vertex(pos2(x, y), c);
        }
    }

    let stride = (cols + 1) as u32;
    for iy in 0..rows as u32 {
        for ix in 0..cols as u32 {
            let tl = iy * stride + ix;
            let tr = tl + 1;
            let bl = (iy + 1) * stride + ix;
            let br = bl + 1;
            mesh.add_triangle(tl, tr, bl);
            mesh.add_triangle(tr, br, bl);
        }
    }
    painter.add(Shape::mesh(mesh));
}

/// Paints a smooth, rounded-bottom gradient scrim inside a rounded card (e.g. Hero Carousel cards)
/// so the dark readability gradient strictly respects the card's bottom CornerRadius with zero bleed.
pub fn paint_rounded_bottom_scrim(
    painter: &Painter,
    card_rect: Rect,
    corner_radius: f32,
    scrim_height: f32,
    max_alpha: u8,
) {
    let h = scrim_height.min(card_rect.height()).max(4.0);
    let r = corner_radius.min(h).min(card_rect.width() * 0.5).max(0.0);
    let y_top = card_rect.bottom() - h;
    let y_arc_start = card_rect.bottom() - r;

    let mut mesh = Mesh::default();
    let mut rows: Vec<(f32, f32, f32, u8)> = Vec::with_capacity(14);

    // Top fade edge (fully transparent)
    rows.push((y_top, card_rect.left(), card_rect.right(), 0));
    if y_arc_start > y_top + 2.0 {
        let mid_y = y_top + (y_arc_start - y_top) * 0.52;
        rows.push((
            mid_y,
            card_rect.left(),
            card_rect.right(),
            (max_alpha as f32 * 0.28).round() as u8,
        ));
        rows.push((
            y_arc_start,
            card_rect.left(),
            card_rect.right(),
            (max_alpha as f32 * 0.72).round() as u8,
        ));
    }

    let arc_steps = 10usize;
    for k in 1..=arc_steps {
        let frac = k as f32 / arc_steps as f32;
        let angle = frac * std::f32::consts::FRAC_PI_2;
        let dy = r * angle.sin();
        let inset = r * (1.0 - angle.cos());
        let y = y_arc_start + dy;
        let xl = (card_rect.left() + inset).min(card_rect.center().x);
        let xr = (card_rect.right() - inset).max(card_rect.center().x);
        let t = ((y - y_top) / h).clamp(0.0, 1.0);
        let alpha = (max_alpha as f32 * (0.35 + 0.65 * t) * t)
            .round()
            .clamp(0.0, 255.0) as u8;
        rows.push((y, xl, xr, alpha));
    }

    for (idx, &(y, xl, xr, a)) in rows.iter().enumerate() {
        let col = Color32::from_rgba_unmultiplied(10, 12, 18, a);
        mesh.colored_vertex(pos2(xl, y), col);
        mesh.colored_vertex(pos2(xr, y), col);
        if idx > 0 {
            let cur = (idx * 2) as u32;
            let prev = cur - 2;
            mesh.add_triangle(prev, prev + 1, cur);
            mesh.add_triangle(prev + 1, cur + 1, cur);
        }
    }
    painter.add(Shape::mesh(mesh));
}

/// Paints a sleek, continuous animated acoustic wave ribbon (used as kinetic decoration inside
/// hero bento cards and live banners).
pub fn paint_wave_ribbon(
    painter: &Painter,
    rect: Rect,
    phase: f32,
    amp: f32,
    freq: f32,
    stroke_w: f32,
    color: Color32,
) {
    let span = rect.width().max(8.0);
    let cy = rect.center().y;
    let steps = ((span / 2.2).ceil() as usize).clamp(12, 120);
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let x = rect.left() + t * span;
        // Envelope gently tapers wave at left and right ends
        let env = (t * std::f32::consts::PI).sin().max(0.0).powf(0.65);
        let y = cy
            + (x * freq - phase).sin() * amp * env
            + (x * freq * 1.7 + phase * 0.6).cos() * amp * 0.28 * env;
        pts.push(pos2(x, y));
    }
    painter.add(Shape::line(pts.clone(), Stroke::new(stroke_w, color)));
    if let (Some(&first), Some(&last)) = (pts.first(), pts.last()) {
        painter.circle_filled(first, stroke_w * 0.5, color);
        painter.circle_filled(last, stroke_w * 0.5, color);
    }
}

/// Paints a smooth circular arc progress ring (e.g. around the mini-player cover disc).
pub fn paint_arc_ring(
    painter: &Painter,
    center: Pos2,
    radius: f32,
    progress: f32,
    stroke_w: f32,
    track_color: Color32,
    active_color: Color32,
) {
    painter.circle_stroke(center, radius, Stroke::new(stroke_w, track_color));
    let frac = progress.clamp(0.0, 1.0);
    if frac <= 0.005 {
        return;
    }
    let segs = ((frac * 48.0).ceil() as usize).clamp(4, 52);
    let mut pts = Vec::with_capacity(segs + 1);
    let start_a = -std::f32::consts::FRAC_PI_2;
    let sweep = frac * TAU;
    for i in 0..=segs {
        let a = start_a + (i as f32 / segs as f32) * sweep;
        pts.push(pos2(
            center.x + a.cos() * radius,
            center.y + a.sin() * radius,
        ));
    }
    painter.add(Shape::line(
        pts.clone(),
        Stroke::new(stroke_w, active_color),
    ));
    if let (Some(&first), Some(&last)) = (pts.first(), pts.last()) {
        painter.circle_filled(first, stroke_w * 0.5, active_color);
        painter.circle_filled(last, stroke_w * 0.5, active_color);
    }
}

/// Paints a 4-bar miniature live kinetic waveform badge (used in editorial header pill).
pub fn paint_mini_live_bars(
    painter: &Painter,
    center: Pos2,
    time_secs: f64,
    playing: bool,
    color: Color32,
) {
    let w = 2.4;
    let gap = 2.4;
    let total_w = w * 4.0 + gap * 3.0;
    let start_x = center.x - total_w * 0.5;
    let max_h = 12.0;
    let phases = [0.2f64, 1.7, 3.1, 4.6];
    let speeds = [6.4f64, 8.2, 5.7, 7.3];
    for i in 0..4 {
        let lvl = if playing {
            0.28 + 0.72 * ((time_secs * speeds[i] + phases[i]).sin() as f32 * 0.5 + 0.5)
        } else {
            [0.32, 0.58, 0.42, 0.28][i]
        };
        let h = (max_h * lvl).max(3.0);
        let x = start_x + i as f32 * (w + gap);
        let r = Rect::from_center_size(pos2(x + w * 0.5, center.y), vec2(w, h));
        painter.rect_filled(r, CornerRadius::same(2), color);
    }
}

/// Smooth top status-bar fade scrim so scrolled content dissolves gracefully beneath system icons.
pub fn paint_top_scrim(painter: &Painter, rect: Rect, surface: Color32, opacity: f32) {
    let op = opacity.clamp(0.0, 1.0);
    if op <= 0.01 {
        return;
    }
    let mut mesh = Mesh::default();
    let stops = [(0.00f32, 255u8), (0.58, 228), (0.84, 110), (1.00, 0)];
    for (idx, (t, a)) in stops.iter().enumerate() {
        let y = rect.top() + rect.height() * *t;
        let alpha = (*a as f32 * op).round().clamp(0.0, 255.0) as u8;
        let col = Color32::from_rgba_unmultiplied(surface.r(), surface.g(), surface.b(), alpha);
        mesh.colored_vertex(pos2(rect.left(), y), col);
        mesh.colored_vertex(pos2(rect.right(), y), col);
        if idx > 0 {
            let cur = (idx * 2) as u32;
            let prev = cur - 2;
            mesh.add_triangle(prev, prev + 1, cur);
            mesh.add_triangle(prev + 1, cur + 1, cur);
        }
    }
    painter.add(Shape::mesh(mesh));
}

/// Smooth bottom surface fade scrim painted underneath the floating split bottom dock
/// so scrolling content dissolves gracefully instead of clipping harshly behind the pills.
pub fn paint_bottom_scrim(painter: &Painter, rect: Rect, surface: Color32) {
    let mut mesh = Mesh::default();
    let stops = [(0.00f32, 0u8), (0.32, 95), (0.65, 215), (1.00, 255)];
    for (idx, (t, a)) in stops.iter().enumerate() {
        let y = rect.top() + rect.height() * *t;
        let col = Color32::from_rgba_unmultiplied(surface.r(), surface.g(), surface.b(), *a);
        mesh.colored_vertex(pos2(rect.left(), y), col);
        mesh.colored_vertex(pos2(rect.right(), y), col);
        if idx > 0 {
            let cur = (idx * 2) as u32;
            let prev = cur - 2;
            mesh.add_triangle(prev, prev + 1, cur);
            mesh.add_triangle(prev + 1, cur + 1, cur);
        }
    }
    painter.add(Shape::mesh(mesh));
}

/// Android 16 / MD3E segmented grouped list item corner radii.
pub fn segmented_item_radius(index: usize, len: usize, outer: u8, inner: u8) -> CornerRadius {
    if len <= 1 {
        return CornerRadius::same(outer);
    }
    if index == 0 {
        CornerRadius {
            nw: outer,
            ne: outer,
            sw: inner,
            se: inner,
        }
    } else if index + 1 == len {
        CornerRadius {
            nw: inner,
            ne: inner,
            sw: outer,
            se: outer,
        }
    } else {
        CornerRadius::same(inner)
    }
}

/// MD3E Connected Button Group corner radii.
pub fn connected_segment_radius(
    index: usize,
    len: usize,
    active_morph: f32,
    outer: f32,
    inner: f32,
) -> CornerRadius {
    let m = active_morph.clamp(0.0, 1.0);
    let inner_r = (inner + (outer - inner) * m).round().clamp(0.0, 255.0) as u8;
    let outer_r = outer.round().clamp(0.0, 255.0) as u8;
    if len <= 1 {
        return CornerRadius::same(outer_r);
    }
    if index == 0 {
        CornerRadius {
            nw: outer_r,
            sw: outer_r,
            ne: inner_r,
            se: inner_r,
        }
    } else if index + 1 == len {
        CornerRadius {
            nw: inner_r,
            sw: inner_r,
            ne: outer_r,
            se: outer_r,
        }
    } else {
        CornerRadius::same(inner_r)
    }
}

/// Sleek Android 16 / Material 3 Expressive Wavy Seekbar:
/// - Gentle smooth sine wave (`amp ~ 2.8dp`) sampled every `1.2dp` with rounded start/end caps.
/// - Clean `6.5dp` stop-gaps flanking a crisp `4.5 x 24dp` vertical capsule thumb.
/// - Signature MD3E end-stop dot at the right tip of the inactive track.
#[allow(clippy::too_many_arguments)]
pub fn paint_wavy_seekbar(
    painter: &Painter,
    rect: Rect,
    progress: f32,
    wave_amp: f32,
    phase: f32,
    active_color: Color32,
    inactive_color: Color32,
    thumb_color: Color32,
) {
    let pad = 6.0;
    let cy = rect.center().y;
    let left = rect.left() + pad;
    let right = rect.right() - pad;
    let track_w = (right - left).max(1.0);
    let frac = progress.clamp(0.0, 1.0);
    let thumb_x = left + frac * track_w;
    let stop_gap = 6.5;

    // Inactive right track (sleek 4dp rounded bar + M3E right end-stop dot)
    let inactive_start = thumb_x + stop_gap;
    if inactive_start < right - 1.5 {
        let inactive_rect =
            Rect::from_min_max(pos2(inactive_start, cy - 2.0), pos2(right, cy + 2.0));
        painter.rect_filled(inactive_rect, CornerRadius::same(2), inactive_color);
        painter.circle_filled(
            pos2(right - 2.0, cy),
            2.0,
            Color32::from_rgba_unmultiplied(
                active_color.r(),
                active_color.g(),
                active_color.b(),
                150,
            ),
        );
    }

    // Active left track (silky sine wave with rounded caps, or clean straight pill when paused)
    let active_end = (thumb_x - stop_gap).max(left);
    if active_end > left + 1.5 {
        let sw = 3.8;
        if wave_amp.abs() < 0.12 {
            let active_rect =
                Rect::from_min_max(pos2(left, cy - sw * 0.5), pos2(active_end, cy + sw * 0.5));
            painter.rect_filled(active_rect, CornerRadius::same(2), active_color);
        } else {
            let span = active_end - left;
            let count = ((span / 1.25).ceil() as usize).clamp(4, 320);
            let mut pts = Vec::with_capacity(count + 1);
            let freq = 0.21f32;
            for i in 0..=count {
                let x = left + (i as f32 / count as f32) * span;
                let edge_taper = ((x - left) / 12.0)
                    .min((active_end - x) / 12.0)
                    .clamp(0.0, 1.0);
                // Smoothstep taper so wave enters/exits endpoints cleanly
                let smooth = edge_taper * edge_taper * (3.0 - 2.0 * edge_taper);
                let y = cy + (x * freq - phase).sin() * wave_amp * smooth;
                pts.push(pos2(x, y));
            }
            painter.add(Shape::line(pts.clone(), Stroke::new(sw, active_color)));
            painter.circle_filled(pts[0], sw * 0.5, active_color);
            painter.circle_filled(*pts.last().unwrap(), sw * 0.5, active_color);
        }
    }

    // MD3E Vertical Capsule Thumb (4.5 x 24 dp)
    let thumb_rect = Rect::from_center_size(pos2(thumb_x, cy), vec2(4.6, 24.0));
    painter.rect_filled(thumb_rect, CornerRadius::same(3), thumb_color);
}

/// Paints 3 lively animated equalizer bars inside a track's artwork badge.
pub fn paint_equalizer_bars(
    painter: &Painter,
    rect: Rect,
    time_secs: f64,
    playing: bool,
    color: Color32,
) {
    let w = 2.8;
    let gap = 3.2;
    let total_w = w * 3.0 + gap * 2.0;
    let start_x = rect.center().x - total_w * 0.5;
    let base_y = rect.bottom() - 8.5;
    let max_h = (rect.height() * 0.42).clamp(10.0, 18.0);

    let phases = [0.0f64, 1.9, 3.6];
    let speeds = [6.2f64, 7.8, 5.4];
    for i in 0..3 {
        let level = if playing {
            0.35 + 0.65 * ((time_secs * speeds[i] + phases[i]).sin() as f32 * 0.5 + 0.5)
        } else {
            [0.42, 0.72, 0.50][i]
        };
        let h = (max_h * level).max(3.5);
        let x = start_x + i as f32 * (w + gap);
        let bar = Rect::from_min_max(pos2(x, base_y - h), pos2(x + w, base_y));
        painter.rect_filled(bar, CornerRadius::same(2), color);
    }
}

/// Paints a silky, rounded-rect-clipped tonal liquid progress wash sweeping from left to right
/// with a gentle, living acoustic sine wave along its feathered leading edge.
#[allow(clippy::too_many_arguments)]
pub fn paint_rounded_progress_wash(
    painter: &Painter,
    rect: Rect,
    corner_r: f32,
    progress: f32,
    wave_phase: f32,
    wave_amp: f32,
    fill_color: Color32,
) {
    let p = progress.clamp(0.0, 1.0);
    if p <= 0.002 || fill_color.a() == 0 || rect.width() <= 2.0 || rect.height() <= 2.0 {
        return;
    }

    let r = corner_r
        .min(rect.height() * 0.5)
        .min(rect.width() * 0.5)
        .max(0.0);
    let h = rect.height();
    let x_prog = rect.left() + rect.width() * p;
    let prog_env = (p * 10.0).min((1.0 - p) * 10.0).clamp(0.0, 1.0);
    let feather = (14.0 * prog_env).max(0.0);

    // Build non-uniform Y samples (extra density in top & bottom corner arcs for razor-sharp corners)
    let mut ys: Vec<f32> = Vec::with_capacity(30);
    let arc_steps = 8usize;
    if r > 0.5 {
        for k in 0..=arc_steps {
            let a = (k as f32 / arc_steps as f32) * std::f32::consts::FRAC_PI_2;
            let y = rect.top() + r * (1.0 - a.cos());
            ys.push(y);
        }
        let mid_steps = 8usize;
        let y0 = rect.top() + r;
        let y1 = rect.bottom() - r;
        if y1 > y0 + 0.5 {
            for k in 1..mid_steps {
                ys.push(y0 + (k as f32 / mid_steps as f32) * (y1 - y0));
            }
        }
        for k in 0..=arc_steps {
            let a = (k as f32 / arc_steps as f32) * std::f32::consts::FRAC_PI_2;
            let y = rect.bottom() - r + r * a.sin();
            ys.push(y);
        }
    } else {
        for k in 0..=16 {
            ys.push(rect.top() + (k as f32 / 16.0) * h);
        }
    }

    let edge_zero =
        Color32::from_rgba_unmultiplied(fill_color.r(), fill_color.g(), fill_color.b(), 0);

    let mut mesh = Mesh::default();
    for (idx, &y) in ys.iter().enumerate() {
        let inset = if r > 0.5 {
            if y < rect.top() + r {
                let dy = (rect.top() + r) - y;
                r - (r * r - dy * dy).max(0.0).sqrt()
            } else if y > rect.bottom() - r {
                let dy = y - (rect.bottom() - r);
                r - (r * r - dy * dy).max(0.0).sqrt()
            } else {
                0.0
            }
        } else {
            0.0
        };
        let x_min = (rect.left() + inset).min(rect.center().x);
        let x_max = (rect.right() - inset).max(rect.center().x);

        let u = ((y - rect.top()) / h).clamp(0.0, 1.0);
        let y_env = (u * std::f32::consts::PI).sin().max(0.0).powf(0.75);
        let wave_dx_raw = ((u * 2.2 * std::f32::consts::PI - wave_phase).sin() * 0.72
            + (u * 3.8 * std::f32::consts::PI + wave_phase * 0.6).cos() * 0.28)
            * wave_amp
            * prog_env
            * y_env;
        let wave_dx = if wave_dx_raw.is_finite() {
            wave_dx_raw
        } else {
            0.0
        };

        let x_edge = (x_prog + wave_dx).clamp(x_min, x_max);
        let x_solid = (x_edge - feather * 0.65).clamp(x_min, x_edge);
        let x_fade = (x_edge + feather * 0.35).clamp(x_edge, x_max);

        // 3 vertices per scanline: left solid, inner solid, outer feathered edge
        mesh.colored_vertex(pos2(x_min, y), fill_color);
        mesh.colored_vertex(pos2(x_solid, y), fill_color);
        mesh.colored_vertex(
            pos2(x_fade, y),
            if feather > 0.5 { edge_zero } else { fill_color },
        );

        if idx > 0 {
            let cur = (idx * 3) as u32;
            let prev = cur - 3;
            // Solid body quad (col 0..1)
            mesh.add_triangle(prev, prev + 1, cur);
            mesh.add_triangle(prev + 1, cur + 1, cur);
            // Soft feathered leading edge quad (col 1..2)
            mesh.add_triangle(prev + 1, prev + 2, cur + 1);
            mesh.add_triangle(prev + 2, cur + 2, cur + 1);
        }
    }
    painter.add(Shape::mesh(mesh));
}

/// Paints a creative per-song acoustic micro-waveform progress scrubber with live playhead
/// energy ripple, smooth pause/play settling, and a tactile glowing playhead pill.
/// Deterministic FNV-1a acoustic waveform seed derived from a track ID.
pub fn track_waveform_seed(track_id: &str) -> u64 {
    let mut seed: u64 = 0xcbf29ce484222325;
    for &b in track_id.as_bytes() {
        seed ^= b as u64;
        seed = seed.wrapping_mul(0x100000001b3);
    }
    seed
}

#[allow(clippy::too_many_arguments)]
pub fn paint_acoustic_waveform_progress(
    painter: &Painter,
    rect: Rect,
    track_seed: u64,
    progress: f32,
    play_energy: f32,
    phase: f32,
    active_color: Color32,
    inactive_color: Color32,
    playhead_color: Color32,
    scrub_expand: f32,
) {
    paint_acoustic_waveform_progress_scaled(
        painter,
        rect,
        track_seed,
        progress,
        play_energy,
        phase,
        active_color,
        inactive_color,
        playhead_color,
        scrub_expand,
        1.0,
    );
}

/// Same as [`paint_acoustic_waveform_progress`], with a `vertical_scale` multiplier (`1.0` = full
/// waveform, `0.0` = collapsed vertically into a single continuous horizontal hairline) used for
/// AutoMix automatic track switches.
#[allow(clippy::too_many_arguments)]
pub fn paint_acoustic_waveform_progress_scaled(
    painter: &Painter,
    rect: Rect,
    track_seed: u64,
    progress: f32,
    play_energy: f32,
    phase: f32,
    active_color: Color32,
    inactive_color: Color32,
    playhead_color: Color32,
    scrub_expand: f32,
    vertical_scale: f32,
) {
    if rect.width() < 24.0 || rect.height() < 4.0 {
        return;
    }

    let bar_w = if rect.height() > 16.0 { 3.2 } else { 2.6 };
    let pitch = if rect.height() > 16.0 { 6.6 } else { 5.4 };
    let count = ((rect.width() / pitch).floor() as usize).clamp(8, 96);
    let total_w = (count - 1) as f32 * pitch + bar_w;
    let start_x = rect.center().x - total_w * 0.5;
    let cy = rect.center().y;
    let max_h = (rect.height() - 2.0).clamp(6.0, 26.0);
    let min_h = if rect.height() > 16.0 { 4.2 } else { 2.6 };
    let line_h: f32 = if rect.height() > 16.0 { 2.2 } else { 1.6 };
    let v_scale = vertical_scale.clamp(0.0, 1.15);
    let line_fuse = crate::ui::motion::smoothstep(0.28, 0.0, v_scale);
    let bar_alpha = (1.0 - line_fuse).clamp(0.0, 1.0);
    let neutral_line_col = lerp_c32(inactive_color, active_color, 0.30);

    if line_fuse > 0.005 {
        let line_r = (line_h * 0.5).ceil().max(1.0) as u8;
        painter.rect_filled(
            Rect::from_center_size(pos2(rect.center().x, cy), vec2(total_w, line_h)),
            CornerRadius::same(line_r),
            neutral_line_col.gamma_multiply(line_fuse),
        );
    }
    if bar_alpha <= 0.005 {
        return;
    }

    let p = progress.clamp(0.0, 1.0);
    let playhead_x = start_x + p * total_w;

    // Derive deterministic musical harmonic seeds per track
    let s1 = ((track_seed & 0xFFFF) as f32 / 65535.0) * TAU;
    let s2 = (((track_seed >> 16) & 0xFFFF) as f32 / 65535.0) * TAU;
    let s3 = (((track_seed >> 32) & 0xFFFF) as f32 / 65535.0) * TAU;
    let energy = play_energy.clamp(0.0, 1.0);
    let scrub = scrub_expand.clamp(0.0, 1.0);

    for i in 0..count {
        let t = if count > 1 {
            i as f32 / (count - 1) as f32
        } else {
            0.5
        };
        let cx = start_x + i as f32 * pitch + bar_w * 0.5;

        // Smooth musical verse/chorus macro contour + phrase cadence + organic hash detail
        let macro_env = 0.56 + 0.44 * (t * std::f32::consts::PI * 2.2 + s1).sin();
        let phrase = 0.50 + 0.50 * (t * std::f32::consts::PI * 6.5 + s2).cos();
        let beat = (t * std::f32::consts::PI * 15.0 + s3).sin().abs();
        let h_mix = ((track_seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add((i as u64).wrapping_mul(1442695040888963407))
            >> 40) as f32)
            / 16777215.0;

        let edge_taper = (t * 8.0).min((1.0 - t) * 8.0).clamp(0.35, 1.0);
        let mut amp = (0.38 * macro_env + 0.28 * phrase + 0.22 * beat + 0.12 * h_mix) * edge_taper;

        // Live acoustic ripple strongest right around the active playhead
        let dist = cx - playhead_x;
        let prox = (-(dist / 24.0).powi(2)).exp();
        if energy > 0.01 {
            let local_wave = ((i as f32 * 0.85 - phase * 1.45).sin() * 0.5 + 0.5) * 0.34 * prox;
            let gentle_travel = if cx <= playhead_x {
                ((i as f32 * 0.45 - phase).sin() * 0.5 + 0.5) * 0.09
            } else {
                0.0
            };
            amp += (local_wave + gentle_travel) * energy;
        }
        // Tactile wave lift under the user's thumb while scrubbing
        if scrub > 0.01 {
            amp += 0.28 * scrub * prox;
        }

        let full_h =
            (min_h + (max_h - min_h) * amp.clamp(0.0, 1.15)).clamp(min_h, max_h + 2.0 * scrub);
        let h = (line_h + (full_h - line_h) * v_scale).max(line_h);
        let lit = ((playhead_x - (cx - bar_w * 0.5)) / bar_w).clamp(0.0, 1.0);
        let base_col = lerp_c32(inactive_color, active_color, lit);
        let col = if line_fuse > 0.001 {
            lerp_c32(base_col, neutral_line_col, line_fuse).gamma_multiply(bar_alpha)
        } else {
            base_col
        };

        let bar = Rect::from_center_size(pos2(cx, cy), vec2(bar_w, h));
        painter.rect_filled(bar, CornerRadius::same(2), col);
    }

    // Glowing vertical playhead pill + soft breathing halo (collapses smoothly into the hairline)
    let halo_pulse = if energy > 0.05 {
        0.5 + 0.5 * (phase * 0.85).sin()
    } else {
        0.0
    };
    let halo_alpha = (0.16 + 0.08 * halo_pulse * energy + 0.12 * scrub).clamp(0.0, 0.40)
        * bar_alpha
        * v_scale.clamp(0.0, 1.0);
    let halo_w = 8.5 + 4.5 * scrub + 1.5 * halo_pulse * energy;
    let full_halo_h = max_h + 3.0 + 3.5 * scrub;
    let halo_h = (line_h + (full_halo_h - line_h) * v_scale).max(line_h);
    if halo_alpha > 0.004 {
        painter.rect_filled(
            Rect::from_center_size(pos2(playhead_x, cy), vec2(halo_w, halo_h)),
            CornerRadius::same((halo_w * 0.5).round() as u8),
            playhead_color.gamma_multiply(halo_alpha),
        );
    }

    let pill_w = 3.0 + 1.0 * scrub;
    let full_pill_h = max_h + 1.2 + 3.0 * scrub;
    let pill_h = (line_h + (full_pill_h - line_h) * v_scale).max(line_h);
    painter.rect_filled(
        Rect::from_center_size(pos2(playhead_x, cy), vec2(pill_w, pill_h)),
        CornerRadius::same(2),
        if bar_alpha < 0.999 {
            playhead_color.gamma_multiply(bar_alpha)
        } else {
            playhead_color
        },
    );
}

fn lerp_c32(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    Color32::from_rgba_unmultiplied(
        (a.r() as f32 + (b.r() as f32 - a.r() as f32) * t).round() as u8,
        (a.g() as f32 + (b.g() as f32 - a.g() as f32) * t).round() as u8,
        (a.b() as f32 + (b.b() as f32 - a.b() as f32) * t).round() as u8,
        (a.a() as f32 + (b.a() as f32 - a.a() as f32) * t).round() as u8,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creative_progress_shapes_produce_no_nan_or_panic() {
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let rect = Rect::from_min_size(pos2(12.0, 12.0), vec2(340.0, 70.0));
            let wave_rect = Rect::from_min_size(pos2(28.0, 66.0), vec2(304.0, 10.5));
            for p in [0.0, 0.001, 0.1, 0.5, 0.999, 1.0] {
                paint_rounded_progress_wash(
                    ui.painter(),
                    rect,
                    22.0,
                    p,
                    1.25,
                    4.5,
                    Color32::from_rgb(214, 227, 255),
                );
                paint_acoustic_waveform_progress(
                    ui.painter(),
                    wave_rect,
                    track_waveform_seed("demo-track"),
                    p,
                    1.0,
                    2.4,
                    Color32::from_rgb(65, 95, 145),
                    Color32::from_rgba_unmultiplied(18, 45, 88, 48),
                    Color32::from_rgb(65, 95, 145),
                    0.5,
                );
            }
            let tall_wave = Rect::from_min_size(pos2(28.0, 96.0), vec2(304.0, 26.0));
            for vs in [0.0, 0.05, 0.14, 0.28, 0.6, 1.0, 1.06] {
                paint_acoustic_waveform_progress_scaled(
                    ui.painter(),
                    tall_wave,
                    track_waveform_seed("next-track"),
                    0.35,
                    1.0,
                    1.2,
                    Color32::from_rgb(65, 95, 145),
                    Color32::from_rgba_unmultiplied(18, 45, 88, 48),
                    Color32::from_rgb(65, 95, 145),
                    0.0,
                    vs,
                );
            }
            paint_wave_ribbon(ui.painter(), wave_rect, 1.0, 3.0, 0.12, 2.0, Color32::WHITE);
            let theme = BusicTheme::from_seed_rgb([65, 95, 145], false);
            for (r, a) in [(0.0, 1.0), (22.0, 0.5), (36.0, 1.0), (120.0, 0.8)] {
                paint_ambient_mesh_rounded(ui.painter(), rect, r, a, &theme, 1.2, true);
            }
            // Verify multi-color cover palette extraction + rounded fluid mesh render cleanly
            let mut img = vec![0u8; 32 * 32 * 4];
            for y in 0..32 {
                for x in 0..32 {
                    let p = (y * 32 + x) * 4;
                    let col: [u8; 3] = match (x < 16, y < 16) {
                        (true, true) => [224, 72, 62],   // coral red
                        (false, true) => [48, 178, 168], // turquoise teal
                        (true, false) => [236, 172, 54], // warm gold
                        (false, false) => [92, 74, 212], // indigo violet
                    };
                    img[p] = col[0];
                    img[p + 1] = col[1];
                    img[p + 2] = col[2];
                    img[p + 3] = 255;
                }
            }
            let (_, _, raw5) = crate::artwork::extract_multi_color_palette(&img, 32, 32);
            let light_fluid = FluidBackgroundPalette::from_cover_samples(raw5, false);
            let dark_fluid = FluidBackgroundPalette::from_cover_samples(raw5, true);
            // Confirm genuinely distinct multi-color blobs in both Light and Dark polarity
            assert_ne!(light_fluid.blobs[0], light_fluid.blobs[1]);
            assert_ne!(dark_fluid.blobs[0], dark_fluid.blobs[1]);
            // Light mode must brighten base & blobs; Dark mode must deepen them
            let luma =
                |c: Color32| 0.299 * c.r() as f32 + 0.587 * c.g() as f32 + 0.114 * c.b() as f32;
            assert!(luma(light_fluid.base) > 210.0);
            assert!(luma(dark_fluid.base) < 55.0);
            for i in 0..4 {
                assert!(luma(light_fluid.blobs[i]) > 150.0);
                assert!(luma(dark_fluid.blobs[i]) < 125.0);
                assert!(luma(light_fluid.blobs[i]) > luma(dark_fluid.blobs[i]) + 50.0);
            }
            for fluid in [&light_fluid, &dark_fluid] {
                for (r, a) in [(0.0, 1.0), (22.0, 0.4), (32.0, 1.0)] {
                    paint_fluid_mesh_rounded(ui.painter(), rect, r, a, fluid, 2.35);
                }
            }
        });
        out.textures_delta.clear();
        assert!(!out.shapes.is_empty());
    }
}
