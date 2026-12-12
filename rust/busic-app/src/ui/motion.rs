use egui::{Context, Id, Rect, pos2};

/// Material 3 Expressive spring physics presets.
#[derive(Debug, Clone, Copy)]
pub struct SpringSpec {
    pub stiffness: f32,
    pub damping_ratio: f32,
}

impl SpringSpec {
    /// Expressive fast spatial spring (snappy press & shape morph with lively bounce).
    pub const FAST_SPATIAL: Self = Self {
        stiffness: 800.0,
        damping_ratio: 0.72,
    };

    /// Expressive default spatial spring (FAB morph, artwork scale, indicator glide).
    pub const DEFAULT_SPATIAL: Self = Self {
        stiffness: 380.0,
        damping_ratio: 0.78,
    };

    /// Critically damped effects spring (color fade, wave amplitude flattening, no overshoot).
    pub const EFFECTS: Self = Self {
        stiffness: 260.0,
        damping_ratio: 1.0,
    };

    /// Expressive launch entrance spring (staggered Home widgets gliding and settling into place).
    pub const GENTLE_ENTRANCE: Self = Self {
        stiffness: 205.0,
        damping_ratio: 0.77,
    };
}

#[derive(Debug, Clone, Copy)]
struct SpringState {
    value: f32,
    velocity: f32,
    last_time: f64,
}

/// Integrates a damped harmonic spring stored in `egui` temporary memory and requests
/// repaints while in motion so transitions feel fluid at 60/120 Hz.
pub fn animate_spring(ctx: &Context, id: Id, target: f32, spec: SpringSpec) -> f32 {
    animate_spring_from(ctx, id, target, target, spec)
}

/// Same as `animate_spring`, but initializes from `initial` on the very first frame so
/// newly mounted elements can spring smoothly from an entry value to `target`.
pub fn animate_spring_from(
    ctx: &Context,
    id: Id,
    initial: f32,
    target: f32,
    spec: SpringSpec,
) -> f32 {
    let now = ctx.input(|i| i.time);
    let mut st = ctx.data_mut(|d| {
        d.get_temp::<SpringState>(id).unwrap_or(SpringState {
            value: initial,
            velocity: 0.0,
            last_time: now,
        })
    });

    let dt = ((now - st.last_time) as f32).clamp(0.0, 0.05);
    st.last_time = now;

    if dt > 0.0 {
        let omega = spec.stiffness.sqrt();
        let c = 2.0 * spec.damping_ratio * omega;
        // Two semi-implicit Euler sub-steps for stability at high stiffness
        let sub_dt = dt * 0.5;
        for _ in 0..2 {
            let accel = -spec.stiffness * (st.value - target) - c * st.velocity;
            st.velocity += accel * sub_dt;
            st.value += st.velocity * sub_dt;
        }
    }

    let settled = (st.value - target).abs() < 0.0015 && st.velocity.abs() < 0.015;
    if settled {
        st.value = target;
        st.velocity = 0.0;
    } else {
        ctx.request_repaint();
    }

    ctx.data_mut(|d| d.insert_temp(id, st));
    st.value
}

/// Immediately sets a spring's value and velocity (e.g. handing off an interactive drag
/// straight into a smooth spring collapse with continuous position and momentum).
pub fn set_spring_state(ctx: &Context, id: Id, value: f32, velocity: f32) {
    let now = ctx.input(|i| i.time);
    ctx.data_mut(|d| {
        d.insert_temp(
            id,
            SpringState {
                value,
                velocity,
                last_time: now,
            },
        );
    });
    ctx.request_repaint();
}

/// Peeks a spring's current value without advancing it.
pub fn peek_spring(ctx: &Context, id: Id, default: f32) -> f32 {
    ctx.data(|d| {
        d.get_temp::<SpringState>(id)
            .map(|s| s.value)
            .unwrap_or(default)
    })
}

#[derive(Debug, Clone, Copy)]
struct PhaseState {
    phase: f32,
    speed: f32,
    last_time: f64,
}

/// Smoothly integrates a continuous phase angle whose angular velocity eases toward
/// `target_speed` without ever snapping back to 0 on play/pause transitions.
pub fn advance_phase(ctx: &Context, id: Id, target_speed: f32) -> f32 {
    let now = ctx.input(|i| i.time);
    let mut st = ctx.data_mut(|d| {
        d.get_temp::<PhaseState>(id).unwrap_or(PhaseState {
            phase: 0.0,
            speed: target_speed,
            last_time: now,
        })
    });

    let dt = ((now - st.last_time) as f32).clamp(0.0, 0.05);
    st.last_time = now;

    let blend = (dt * 6.0).clamp(0.0, 1.0);
    st.speed += (target_speed - st.speed) * blend;
    st.phase = (st.phase + st.speed * dt).rem_euclid(std::f32::consts::TAU * 16.0);

    if st.speed.abs() > 0.005 || (target_speed - st.speed).abs() > 0.005 {
        ctx.request_repaint();
    }

    ctx.data_mut(|d| d.insert_temp(id, st));
    st.phase
}

/// Reads the current phase angle stored by [`advance_phase`] without mutating it.
pub fn peek_phase(ctx: &Context, id: Id) -> f32 {
    ctx.data(|d| d.get_temp::<PhaseState>(id).map(|s| s.phase).unwrap_or(0.0))
}

/// Tracks a view's entrance epoch so staggered child elements glide in smoothly whenever
/// the view appears or its `epoch` changes (e.g. switching back to the Home tab).
pub fn stagger_entrance(
    ctx: &Context,
    scope_id: Id,
    epoch: u64,
    index: usize,
    stagger_secs: f32,
) -> f32 {
    let now = ctx.input(|i| i.time);
    let epoch_id = scope_id.with("epoch");
    let start_id = scope_id.with("start_t");

    let start_t = ctx.data_mut(|d| {
        let prev_epoch = d.get_temp::<u64>(epoch_id);
        if prev_epoch != Some(epoch) {
            d.insert_temp(epoch_id, epoch);
            d.insert_temp(start_id, now);
            now
        } else {
            d.get_temp::<f64>(start_id).unwrap_or_else(|| {
                d.insert_temp(start_id, now);
                now
            })
        }
    });

    let elapsed = (now - start_t) as f32;
    let delay = index as f32 * stagger_secs;
    let target = if elapsed >= delay { 1.0 } else { 0.0 };
    if elapsed < delay {
        ctx.request_repaint();
    }
    animate_spring_from(
        ctx,
        scope_id.with(("stagger_item", epoch, index)),
        0.0,
        target,
        SpringSpec::GENTLE_ENTRANCE,
    )
}

/// Evaluates a 1D cubic Bézier easing curve `cubic-bezier(x1, y1, x2, y2)` at normalized time `t`.
pub fn cubic_bezier_ease(x1: f32, y1: f32, x2: f32, y2: f32, t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    // Solve B_x(u) = t for u via Newton-Raphson with safe clamping
    let mut u = t;
    for _ in 0..6 {
        let inv = 1.0 - u;
        let x = 3.0 * inv * inv * u * x1 + 3.0 * inv * u * u * x2 + u * u * u;
        let dx = 3.0 * inv * inv * x1 + 6.0 * inv * u * (x2 - x1) + 3.0 * u * u * (1.0 - x2);
        if dx.abs() < 1e-5 {
            break;
        }
        u = (u - (x - t) / dx).clamp(0.0, 1.0);
    }
    let inv = 1.0 - u;
    (3.0 * inv * inv * u * y1 + 3.0 * inv * u * u * y2 + u * u * u).clamp(0.0, 1.0)
}

/// Official Material 3 Emphasized Decelerate curve (`cubic-bezier(0.05, 0.7, 0.1, 1.0)`)
/// for expanding shared-element containers and entering sub-screens.
#[inline]
pub fn m3_emphasized_decelerate(t: f32) -> f32 {
    cubic_bezier_ease(0.05, 0.7, 0.1, 1.0, t)
}

/// Official Material 3 Emphasized standard curve (`cubic-bezier(0.2, 0.0, 0.0, 1.0)`)
/// for returning sub-screens and collapsing shared-element containers back into cards.
#[inline]
pub fn m3_emphasized_standard(t: f32) -> f32 {
    cubic_bezier_ease(0.2, 0.0, 0.0, 1.0, t)
}

#[inline]
pub fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if (edge1 - edge0).abs() < 1e-6 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
pub fn lerp_rect(a: Rect, b: Rect, t: f32) -> Rect {
    Rect::from_min_max(
        pos2(
            egui::lerp(a.min.x..=b.min.x, t),
            egui::lerp(a.min.y..=b.min.y, t),
        ),
        pos2(
            egui::lerp(a.max.x..=b.max.x, t),
            egui::lerp(a.max.y..=b.max.y, t),
        ),
    )
}
