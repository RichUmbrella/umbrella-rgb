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
}

impl EffectKind {
    pub const ALL: [EffectKind; 8] = [
        EffectKind::Rainbow,
        EffectKind::SpectrumCycle,
        EffectKind::Breathing,
        EffectKind::Wave,
        EffectKind::Ripple,
        EffectKind::Gradient,
        EffectKind::Starfield,
        EffectKind::Comet,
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
        }
    }

    pub fn from_label(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.label().eq_ignore_ascii_case(s))
    }

    /// Whether the effect uses the user's colours (vs. a built-in rainbow).
    pub fn uses_colors(self) -> bool {
        !matches!(self, EffectKind::Rainbow | EffectKind::SpectrumCycle)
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
    pub fn sample(&self, x: f32, y: f32, t: f32, seed: u32) -> Rgb {
        let rate = self.rate();
        let a = self.axis(x, y);
        match self.kind {
            EffectKind::Rainbow => Hsv::new((a - t * rate) * 360.0, 1.0, 1.0).to_rgb(),
            EffectKind::SpectrumCycle => Hsv::new(t * rate * 360.0, 1.0, 1.0).to_rgb(),
            EffectKind::Breathing => {
                let cycle = t * rate * 0.5;
                let level = 0.5 - 0.5 * (cycle * std::f32::consts::TAU).cos();
                let ci = cycle.floor() as usize;
                self.color(ci).scale(level * level)
            }
            EffectKind::Wave => {
                let v = 0.5 + 0.5 * ((a * 2.0 - t * rate) * std::f32::consts::TAU).sin();
                self.color(0).lerp(self.color(1), v)
            }
            EffectKind::Gradient => self.palette(a - t * rate * 0.25),
            EffectKind::Ripple => {
                let (dx, dy) = (x - 0.5, y - 0.5);
                let d = (dx * dx + dy * dy).sqrt() * std::f32::consts::SQRT_2;
                let period = 1.0 / rate;
                let mut out = Rgb::BLACK;
                // Up to three rings alive at once.
                for k in 0..3 {
                    let phase = (t / period + k as f32 / 3.0).rem_euclid(1.0);
                    let ring = phase * 1.3;
                    let w = (1.0 - ((d - ring).abs() / 0.12)).max(0.0);
                    let c = self.color(((t / period) as usize + k) % self.colors.len().max(1));
                    out = out.saturating_add(c.scale(w * (1.0 - phase)));
                }
                out
            }
            EffectKind::Starfield => {
                // Each LED twinkles on its own pseudo-random schedule.
                let h = hash(seed);
                let period = 0.6 + (h & 0xFF) as f32 / 255.0 * 1.4;
                let offset = ((h >> 8) & 0xFFFF) as f32 / 65535.0;
                let p = (t * rate * 1.5 / period + offset).rem_euclid(1.0);
                let level = if p < 0.3 { (p / 0.3).powi(2) } else { (1.0 - (p - 0.3) / 0.7).max(0.0).powi(3) };
                let ci = (hash(seed ^ (t * rate * 1.5 / period + offset) as u32) as usize) % self.colors.len().max(1);
                self.color(ci).scale(level)
            }
            EffectKind::Comet => {
                let head = (t * rate * 0.7).rem_euclid(1.0) * 1.4 - 0.2;
                let behind = head - a;
                let level = if behind < 0.0 { (1.0 + behind / 0.03).max(0.0) } else { (1.0 - behind / 0.35).max(0.0).powi(2) };
                let lap = (t * rate * 0.7).floor() as usize;
                self.color(lap).scale(level)
            }
        }
    }
}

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
    pub fn render(&self, fx: &EffectConfig, t: f32, out: &mut [Vec<Rgb>]) {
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
        assert_eq!(fx.sample(0.5, 0.5, period / 2.0, 0), Rgb::WHITE);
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
                    canvas.render(&fx, t as f32 * 0.37, &mut out);
                    assert_eq!(out[0].len(), 10);
                }
            }
            fx.colors.clear();
            canvas.render(&fx, 1.0, &mut out);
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
            canvas.render(&fx, f as f32 / 30.0, &mut out);
        }
        let per_second = start.elapsed();
        // Generous bound so debug builds on slow CI pass; release is ~100x lower.
        assert!(per_second.as_millis() < 200, "{per_second:?}");
    }
}
