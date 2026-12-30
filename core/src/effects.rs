// SPDX-License-Identifier: GPL-2.0-or-later
//! Software effects engine.
//!
//! Every effect is a pure function of (position on a shared canvas, time).
//! Devices are placed on the canvas by their `physical_x/physical_y`, and
//! each LED by its normalised position on the device picture, so a wave runs
//! across GPU, RAM and fans in physical order.

use crate::color::{Hsv, Rgb};
use crate::device::DeviceInfo;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectKind {
    Rainbow,
    SpectrumCycle,
    Breathing,
    Wave,
    Ripple,
    Gradient,
    Starfield,
    Comet,
    Fire,
    Aurora,
    Scanner,
    Rain,
}

impl EffectKind {
    pub const ALL: [EffectKind; 12] = [
        EffectKind::Rainbow,
        EffectKind::SpectrumCycle,
        EffectKind::Breathing,
        EffectKind::Wave,
        EffectKind::Ripple,
        EffectKind::Gradient,
        EffectKind::Starfield,
        EffectKind::Comet,
        EffectKind::Fire,
        EffectKind::Aurora,
        EffectKind::Scanner,
        EffectKind::Rain,
    ];

    pub fn label(self) -> &'static str {
        match self {
            EffectKind::Rainbow => "Rainbow",
            EffectKind::SpectrumCycle => "Spectrum cycle",
            EffectKind::Breathing => "Breathing",
            EffectKind::Wave => "Wave",
            EffectKind::Ripple => "Ripple",
            EffectKind::Gradient => "Gradient",
            EffectKind::Starfield => "Starfield",
            EffectKind::Comet => "Comet",
            EffectKind::Fire => "Fire",
            EffectKind::Aurora => "Aurora",
            EffectKind::Scanner => "Scanner",
            EffectKind::Rain => "Rain",
        }
    }

    pub fn from_label(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.label().eq_ignore_ascii_case(s))
    }

    /// Whether the effect uses the user's colours (vs. a built-in rainbow).
    pub fn uses_colors(self) -> bool {
        !matches!(self, EffectKind::Rainbow | EffectKind::SpectrumCycle)
    }

    /// Whether the direction setting changes anything for this effect.
    pub fn uses_direction(self) -> bool {
        use EffectKind::*;
        matches!(self, Rainbow | Wave | Gradient | Comet | Aurora | Scanner)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    #[default]
    Right,
    Left,
    Down,
    Up,
    Out,
    In,
}

impl Direction {
    pub const ALL: [Direction; 6] = [Direction::Right, Direction::Left, Direction::Down, Direction::Up, Direction::Out, Direction::In];
    pub fn label(self) -> &'static str {
        match self {
            Direction::Right => "Left to right",
            Direction::Left => "Right to left",
            Direction::Down => "Top to bottom",
            Direction::Up => "Bottom to top",
            Direction::Out => "Centre outwards",
            Direction::In => "Edges inwards",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EffectConfig {
    pub kind: EffectKind,
    /// 0..=100
    pub speed: u8,
    #[serde(default)]
    pub direction: Direction,
    #[serde(default)]
    pub colors: Vec<Rgb>,
    /// Sync all devices on one canvas (true) or run per device (false).
    #[serde(default = "yes")]
    pub synced: bool,
}

fn yes() -> bool {
    true
}

impl EffectConfig {
    pub fn new(kind: EffectKind) -> Self {
        EffectConfig {
            kind,
            speed: 50,
            direction: Direction::Right,
            colors: vec![Rgb::new(0, 120, 255), Rgb::new(255, 0, 140)],
            synced: true,
        }
    }

    fn color(&self, i: usize) -> Rgb {
        if self.colors.is_empty() {
            Rgb::WHITE
        } else {
            self.colors[i % self.colors.len()]
        }
    }

    /// Smoothly sample the colour list as a looping palette, `t` in any range.
    fn palette(&self, t: f32) -> Rgb {
        let n = self.colors.len().max(1);
        let t = t.rem_euclid(1.0) * n as f32;
        let i = t.floor() as usize;
        self.color(i).lerp(self.color(i + 1), t.fract())
    }

    /// Effect "speed" in cycles per second (0.05 .. 2.0).
    fn rate(&self) -> f32 {
        let s = self.speed.min(100) as f32 / 100.0;
        0.05 + s * s * 1.95
    }

    /// Phase coordinate for directional effects.
    fn axis(&self, x: f32, y: f32) -> f32 {
        let (dx, dy) = (x - 0.5, y - 0.5);
        match self.direction {
            Direction::Right => x,
            Direction::Left => 1.0 - x,
            Direction::Down => y,
            Direction::Up => 1.0 - y,
            Direction::Out => (dx * dx + dy * dy).sqrt() * std::f32::consts::SQRT_2,
            Direction::In => 1.0 - (dx * dx + dy * dy).sqrt() * std::f32::consts::SQRT_2,
        }
    }

    /// Colour at canvas position (x, y) in 0..=1 at time `t` seconds.
    /// `seed` distinguishes LEDs for random-looking effects.
    pub fn sample(&self, x: f32, y: f32, t: f64, seed: u32) -> Rgb {
        // Cycles so far, wrapped while still f64: as plain f32 seconds, motion
        // turns visibly choppy after the app has been running for a day or two.
        let cycles = (t * self.rate() as f64).rem_euclid(5040.0) as f32;
        let a = self.axis(x, y);
        match self.kind {
            EffectKind::Rainbow => Hsv::new((a - cycles) * 360.0, 1.0, 1.0).to_rgb(),
            EffectKind::SpectrumCycle => Hsv::new(cycles * 360.0, 1.0, 1.0).to_rgb(),
            EffectKind::Breathing => {
                let cycle = cycles * 0.5;
                let level = 0.5 - 0.5 * (cycle * std::f32::consts::TAU).cos();
                let ci = cycle.floor() as usize;
                self.color(ci).scale(level * level)
            }
            EffectKind::Wave => {
                let v = 0.5 + 0.5 * ((a * 2.0 - cycles) * std::f32::consts::TAU).sin();
                self.color(0).lerp(self.color(1), v)
            }
            EffectKind::Gradient => self.palette(a - cycles * 0.25),
            EffectKind::Ripple => {
                let (dx, dy) = (x - 0.5, y - 0.5);
                let d = (dx * dx + dy * dy).sqrt() * std::f32::consts::SQRT_2;
                let mut out = Rgb::BLACK;
                // Up to three rings alive at once.
                for k in 0..3 {
                    let phase = (cycles + k as f32 / 3.0).rem_euclid(1.0);
                    let ring = phase * 1.3;
                    let w = (1.0 - ((d - ring).abs() / 0.12)).max(0.0);
                    let c = self.color((cycles as usize + k) % self.colors.len().max(1));
                    out = out.saturating_add(c.scale(w * (1.0 - phase)));
                }
                out
            }
            EffectKind::Starfield => {
                // Each LED twinkles on its own pseudo-random schedule.
                let h = hash(seed);
                let period = 0.6 + (h & 0xFF) as f32 / 255.0 * 1.4;
                let offset = ((h >> 8) & 0xFFFF) as f32 / 65535.0;
                let p = (cycles * 1.5 / period + offset).rem_euclid(1.0);
                let level = if p < 0.3 { (p / 0.3).powi(2) } else { (1.0 - (p - 0.3) / 0.7).max(0.0).powi(3) };
                let ci = (hash(seed ^ (cycles * 1.5 / period + offset) as u32) as usize) % self.colors.len().max(1);
                self.color(ci).scale(level)
            }
            EffectKind::Comet => {
                let head = (cycles * 0.7).rem_euclid(1.0) * 1.4 - 0.2;
                let behind = head - a;
                let level = if behind < 0.0 { (1.0 + behind / 0.03).max(0.0) } else { (1.0 - behind / 0.35).max(0.0).powi(2) };
                let lap = (cycles * 0.7).floor() as usize;
                self.color(lap).scale(level)
            }
            EffectKind::Fire => {
                // Flames rise from the bottom: noise scrolls up, heat fades towards the top.
                let n = noise(x * 5.0, y * 3.0 + cycles * 3.0) * 0.65 + noise(x * 11.0 + 7.0, y * 6.0 + cycles * 5.0) * 0.35;
                let heat = (n * 1.1 + (y - 0.5) * 0.5).clamp(0.05, 1.0);
                if heat < 0.6 {
                    self.color(0).scale(heat / 0.6)
                } else {
                    self.color(0).lerp(self.color(1), (heat - 0.6) / 0.4)
                }
            }
            EffectKind::Aurora => {
                let hue = noise(a * 2.5 + cycles * 0.3, cycles * 0.2);
                let veil = noise(a * 4.0 - cycles * 0.4, 20.0 + cycles * 0.3);
                self.palette(hue * 1.2 + cycles * 0.05).scale(0.2 + 0.8 * veil)
            }
            EffectKind::Scanner => {
                // One bright spot sweeping back and forth.
                let p = (cycles * 0.5).rem_euclid(1.0) * 2.0;
                let head = if p < 1.0 { p } else { 2.0 - p };
                self.color((cycles * 0.5) as usize).scale((1.0 - (a - head).abs() / 0.25).max(0.0).powi(2))
            }
            EffectKind::Rain => {
                // Twelve columns, each with drops falling at its own pace.
                let col = hash((x * 11.99) as u32 + 1);
                let fall = cycles * (0.5 + (col & 0xFF) as f32 / 512.0) + ((col >> 8) & 0xFFFF) as f32 / 65535.0;
                let behind = fall.rem_euclid(1.0) * 1.4 - 0.1 - y;
                let level = if behind < 0.0 { (1.0 + behind / 0.05).max(0.0) } else { (1.0 - behind / 0.4).max(0.0).powi(2) };
                self.color(hash(col ^ fall as u32) as usize % self.colors.len().max(1)).scale(level)
            }
        }
    }
}

/// Smooth value noise in 0..=1; one unit is roughly one bump.
fn noise(x: f32, y: f32) -> f32 {
    let (xi, yi) = (x.floor(), y.floor());
    let at = |dx: f32, dy: f32| {
        let h = hash(((xi + dx) as i32 as u32).wrapping_mul(0x9E37_79B1) ^ ((yi + dy) as i32 as u32).wrapping_mul(0x85EB_CA77));
        (h & 0xFFFF) as f32 / 65535.0
    };
    let ease = |f: f32| f * f * (3.0 - 2.0 * f);
    let (fx, fy) = (ease(x - xi), ease(y - yi));
    let top = at(0.0, 0.0) + (at(1.0, 0.0) - at(0.0, 0.0)) * fx;
    let bottom = at(0.0, 1.0) + (at(1.0, 1.0) - at(0.0, 1.0)) * fx;
    top + (bottom - top) * fy
}

/// Ready-made colour sets for effects.
pub const PALETTES: [(&str, [Rgb; 3]); 11] = [
    ("Umbrella", [Rgb::new(239, 40, 50), Rgb::new(20, 190, 110), Rgb::new(40, 100, 255)]),
    ("Ocean", [Rgb::new(0, 40, 160), Rgb::new(0, 160, 210), Rgb::new(0, 255, 180)]),
    ("Sunset", [Rgb::new(255, 70, 0), Rgb::new(120, 0, 190), Rgb::new(255, 0, 90)]),
    ("Aurora", [Rgb::new(0, 255, 120), Rgb::new(0, 190, 200), Rgb::new(130, 40, 255)]),
    ("Neon", [Rgb::new(255, 0, 150), Rgb::new(0, 220, 255), Rgb::new(120, 0, 255)]),
    ("Ember", [Rgb::new(255, 40, 0), Rgb::new(255, 150, 0), Rgb::new(180, 10, 0)]),
    ("Forest", [Rgb::new(0, 140, 40), Rgb::new(120, 220, 0), Rgb::new(0, 90, 70)]),
    ("Ice", [Rgb::new(200, 240, 255), Rgb::new(40, 160, 255), Rgb::new(0, 60, 200)]),
    ("Candy", [Rgb::new(255, 60, 140), Rgb::new(255, 170, 200), Rgb::new(90, 200, 255)]),
    ("Royal", [Rgb::new(90, 0, 255), Rgb::new(200, 0, 220), Rgb::new(255, 180, 40)]),
    ("Mint", [Rgb::new(60, 255, 190), Rgb::new(200, 255, 230), Rgb::new(0, 170, 150)]),
];

fn hash(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

/// Precomputed canvas positions for every LED of a set of devices.
#[derive(Clone, Debug, Default)]
pub struct Canvas {
    /// Per device: list of (x, y, seed).
    pub devices: Vec<Vec<(f32, f32, u32)>>,
}

impl Canvas {
    /// Build a canvas. With `synced`, LEDs sit around their device's physical
    /// position; otherwise each device fills the whole canvas.
    pub fn build(infos: &[&DeviceInfo], synced: bool) -> Self {
        let mut seed = 1u32;
        let devices = infos
            .iter()
            .map(|d| {
                d.leds()
                    .map(|(_, l)| {
                        seed = seed.wrapping_add(1);
                        let (x, y) = if synced {
                            // Each device occupies a 0.2 × 0.2 square on the canvas.
                            (d.physical_x + (l.x - 0.5) * 0.2, d.physical_y + (l.y - 0.5) * 0.2)
                        } else {
                            (l.x, l.y)
                        };
                        (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0), seed)
                    })
                    .collect()
            })
            .collect();
        Canvas { devices }
    }

    /// Render one frame. `out[i]` receives the colours for device `i`.
    pub fn render(&self, fx: &EffectConfig, t: f64, out: &mut [Vec<Rgb>]) {
        for (dev, buf) in self.devices.iter().zip(out.iter_mut()) {
            buf.clear();
            buf.extend(dev.iter().map(|&(x, y, s)| fx.sample(x, y, t, s)));
        }
    }
}

/// Clamp a frame rate to the supported range (5..=60 fps).
pub fn clamp_fps(fps: u32) -> u32 {
    fps.clamp(5, 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::{DeviceType, Mode, Zone};

    fn dev(x: f32) -> DeviceInfo {
        DeviceInfo {
            id: format!("d{x}"),
            name: "d".into(),
            vendor: "v".into(),
            kind: DeviceType::Fan,
            location: String::new(),
            driver: "mock".into(),
            match_key: None,
            zones: vec![Zone::linear("strip", 10, 0.5)],
            modes: vec![Mode::simple("Direct", 0).per_led().direct()],
            physical_x: x,
            physical_y: 0.5,
            min_write_interval_ms: 0,
        }
    }

    #[test]
    fn spectrum_cycle_is_uniform_and_moves() {
        let fx = EffectConfig::new(EffectKind::SpectrumCycle);
        let a = fx.sample(0.1, 0.1, 0.0, 1);
        let b = fx.sample(0.9, 0.9, 0.0, 2);
        assert_eq!(a, b);
        assert_ne!(fx.sample(0.1, 0.1, 1.0, 1), a);
        assert_eq!(a, Rgb::RED);
    }

    #[test]
    fn rainbow_varies_across_canvas() {
        let fx = EffectConfig::new(EffectKind::Rainbow);
        assert_ne!(fx.sample(0.0, 0.5, 0.0, 0), fx.sample(0.5, 0.5, 0.0, 0));
    }

    #[test]
    fn breathing_reaches_off_and_full() {
        let mut fx = EffectConfig::new(EffectKind::Breathing);
        fx.colors = vec![Rgb::WHITE];
        let period = 2.0 / fx.rate();
        assert_eq!(fx.sample(0.5, 0.5, 0.0, 0), Rgb::BLACK);
        assert_eq!(fx.sample(0.5, 0.5, period as f64 / 2.0, 0), Rgb::WHITE);
    }

    #[test]
    fn wave_direction_reverses() {
        let mut fx = EffectConfig::new(EffectKind::Wave);
        fx.colors = vec![Rgb::BLACK, Rgb::WHITE];
        let r = fx.sample(0.2, 0.5, 0.3, 0);
        fx.direction = Direction::Left;
        let l = fx.sample(0.8, 0.5, 0.3, 0);
        assert_eq!(r, l);
    }

    #[test]
    fn all_effects_render_without_panicking() {
        let d1 = dev(0.2);
        let d2 = dev(0.8);
        let canvas = Canvas::build(&[&d1, &d2], true);
        let mut out = vec![Vec::new(), Vec::new()];
        for k in EffectKind::ALL {
            let mut fx = EffectConfig::new(k);
            for dir in Direction::ALL {
                fx.direction = dir;
                for t in 0..20 {
                    canvas.render(&fx, t as f64 * 0.37, &mut out);
                    assert_eq!(out[0].len(), 10);
                }
            }
            fx.colors.clear();
            canvas.render(&fx, 1.0, &mut out);
        }
    }

    #[test]
    fn effects_stay_smooth_after_a_month() {
        // Neighbouring 30 fps frames must still differ a little, not freeze and jump.
        let fx = EffectConfig::new(EffectKind::Rainbow);
        let t = 30.0 * 86400.0;
        let frames: Vec<Rgb> = (0..30).map(|i| fx.sample(0.3, 0.5, t + i as f64 / 30.0, 0)).collect();
        assert!(frames.windows(2).all(|w| w[0] != w[1]));
    }

    #[test]
    fn new_effects_light_up_and_move() {
        for k in [EffectKind::Fire, EffectKind::Aurora, EffectKind::Scanner, EffectKind::Rain] {
            let fx = EffectConfig::new(k);
            let at = |t: f64| (0..100).map(|i| fx.sample((i % 10) as f32 / 10.0, (i / 10) as f32 / 10.0, t, i)).collect::<Vec<_>>();
            assert!(at(1.0).iter().any(|c| c.r.max(c.g).max(c.b) > 100), "{k:?} is dark");
            assert_ne!(at(1.0), at(1.3), "{k:?} stands still");
        }
    }

    #[test]
    fn synced_canvas_places_devices_apart() {
        let d1 = dev(0.1);
        let d2 = dev(0.9);
        let c = Canvas::build(&[&d1, &d2], true);
        assert!(c.devices[0][0].0 < 0.25);
        assert!(c.devices[1][0].0 > 0.75);
        let c = Canvas::build(&[&d1, &d2], false);
        assert_eq!(c.devices[0][0].0, c.devices[1][0].0);
    }

    #[test]
    fn render_cost_is_small() {
        // 30 fps × 600 LEDs should cost well under 2 % of one core.
        let devs: Vec<DeviceInfo> = (0..60).map(|i| dev(i as f32 / 60.0)).collect();
        let refs: Vec<&DeviceInfo> = devs.iter().collect();
        let canvas = Canvas::build(&refs, true);
        let mut out = vec![Vec::new(); 60];
        let fx = EffectConfig::new(EffectKind::Ripple);
        let start = std::time::Instant::now();
        for f in 0..30 {
            canvas.render(&fx, f as f64 / 30.0, &mut out);
        }
        let per_second = start.elapsed();
        // Generous bound so debug builds on slow CI pass; release is ~100x lower.
        assert!(per_second.as_millis() < 200, "{per_second:?}");
    }
}
