// SPDX-License-Identifier: GPL-2.0-or-later
//! Presets (a "look" applied to every device) and profiles (full saved state).

use crate::color::Rgb;
use crate::device::DeviceState;
use crate::effects::{Direction, EffectConfig, EffectKind};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// What a preset does when applied.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Look {
    /// Every LED one colour, using the device's static/direct mode.
    Static { color: Rgb },
    /// A software effect over all devices.
    Effect { effect: EffectConfig },
    /// A named hardware mode where the device has it (falls back to static).
    Hardware { mode: String, color: Rgb, speed: u8 },
    /// All LEDs off.
    Off,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    pub look: Look,
    #[serde(default)]
    pub builtin: bool,
}

impl Preset {
    fn builtin(name: &str, look: Look) -> Self {
        Preset { name: name.into(), look, builtin: true }
    }
}

/// Built-in looks as (group, preset). Groups are the filter names in the app.
pub fn grouped_presets() -> Vec<(&'static str, Preset)> {
    use EffectKind::*;
    let fx = |group, name, kind, speed, colors: &[u32], direction| {
        let colors = colors.iter().map(|&c| hex(c)).collect();
        (group, Preset::builtin(name, Look::Effect { effect: EffectConfig { kind, speed, direction, colors, synced: true } }))
    };
    let solid = |name, c| ("Solid", Preset::builtin(name, Look::Static { color: hex(c) }));
    let (right, up, out) = (Direction::Right, Direction::Up, Direction::Out);
    vec![
        fx("Vivid", "Rainbow Wave", Rainbow, 40, &[], right),
        fx("Calm", "Ocean", Gradient, 30, &[0x002878, 0x00A0C8, 0x00FFB4], right),
        fx("Calm", "Sunset", Gradient, 20, &[0xFF3C00, 0xFF005A, 0x7800A0], up),
        fx("Calm", "Starry Night", Starfield, 45, &[0xFFFFFF, 0x78A0FF], right),
        fx("Calm", "Northern Lights", Aurora, 35, &[0x00FF78, 0x00BEC8, 0x8228FF], right),
        fx("Nature", "Campfire", Fire, 40, &[0xFF3200, 0xFFB400], up),
        fx("Vivid", "Cyberpunk", Wave, 35, &[0xFF0096, 0x00DCFF], right),
        fx("Vivid", "Vaporwave", Gradient, 35, &[0xFF4FD8, 0x7A3CFF, 0x00E5FF], right),
        fx("Vivid", "Hyperdrive", Comet, 60, &[0xFFFFFF, 0x4A86F7], right),
        fx("Vivid", "Night Rider", Scanner, 45, &[0xFF0000], right),
        fx("Vivid", "Digital Rain", Rain, 45, &[0x00FF46, 0x00B432], right),
        fx("Vivid", "Party", SpectrumCycle, 60, &[], right),
        fx("Vivid", "Neon Pulse", Ripple, 45, &[0xFF0096, 0x00DCFF, 0x7800FF], out),
        fx("Vivid", "Breathing Red", Breathing, 35, &[0xFF0000], right),
        fx("Calm", "Slow Breath", Breathing, 15, &[0x2878FF, 0x00C8B4], right),
        fx("Calm", "Lavender Haze", Aurora, 20, &[0x7850FF, 0xC88CFF, 0x5078FF], right),
        fx("Calm", "Candlelight", Fire, 15, &[0xFF6A14, 0xFFA03C], up),
        fx("Nature", "Deep Forest", Aurora, 25, &[0x007828, 0x78C800, 0x005A46], right),
        fx("Nature", "Lava", Fire, 20, &[0xC80A00, 0xFF6400], up),
        fx("Nature", "Rainfall", Rain, 35, &[0x3C8CFF, 0x96D2FF], right),
        fx("Nature", "Glacier", Wave, 20, &[0x003CC8, 0xC8F0FF], right),
        fx("Nature", "Fireflies", Starfield, 25, &[0xC8FF28, 0xFFC828], right),
        fx("Nature", "Cherry Blossom", Gradient, 20, &[0xFF5AA0, 0xFFC8DC, 0xFF78B4], right),
        fx("Seasonal", "Halloween", Fire, 45, &[0xFF5000, 0x8C00FF], up),
        fx("Seasonal", "Christmas", Wave, 25, &[0xFF0000, 0x00B428], right),
        fx("Seasonal", "Snowfall", Starfield, 35, &[0xFFFFFF, 0xB4DCFF], right),
        fx("Seasonal", "New Year", Starfield, 70, &[0xFFC83C, 0xFFFFFF, 0xFF3C78], right),
        fx("Seasonal", "Summer", Gradient, 30, &[0xFFD23C, 0xFF7828, 0x00C8D2], right),
        solid("Static White", 0xFFFFFF),
        solid("Warm White", 0xFFA050),
        solid("Ice Blue", 0x50B4FF),
        solid("Emerald", 0x00C85A),
        solid("Violet", 0x8C28FF),
        solid("Hot Pink", 0xFF1478),
        ("Solid", Preset::builtin("Off", Look::Off)),
    ]
}

fn hex(c: u32) -> Rgb {
    Rgb::new((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

pub fn builtin_presets() -> Vec<Preset> {
    grouped_presets().into_iter().map(|(_, p)| p).collect()
}

/// A saved snapshot of every device plus the running effect.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct Profile {
    pub name: String,
    /// Keyed by `DeviceInfo::id`.
    #[serde(default)]
    pub devices: BTreeMap<String, DeviceState>,
    /// Software effect running when the profile is active.
    #[serde(default)]
    pub effect: Option<EffectConfig>,
    /// Global brightness 0..=100.
    #[serde(default = "full")]
    pub brightness: u8,
}

fn full() -> u8 {
    100
}

impl Profile {
    pub fn new(name: &str) -> Self {
        Profile { name: name.into(), devices: BTreeMap::new(), effect: None, brightness: 100 }
    }
}

/// Make a user-facing name unique among `existing` ("Ocean" → "Ocean 2").
pub fn unique_name(base: &str, existing: &[String]) -> String {
    let base = base.trim();
    let base = if base.is_empty() { "Untitled" } else { base };
    if !existing.iter().any(|e| e.eq_ignore_ascii_case(base)) {
        return base.to_string();
    }
    (2..).map(|i| format!("{base} {i}")).find(|n| !existing.iter().any(|e| e.eq_ignore_ascii_case(n))).expect("infinite iterator")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtins_include_required_presets() {
        let names: Vec<String> = builtin_presets().into_iter().map(|p| p.name).collect();
        for n in ["Static White", "Rainbow Wave", "Ocean", "Sunset", "Breathing Red", "Off"] {
            assert!(names.iter().any(|x| x == n), "missing {n}");
        }
        // Presets are looked up by name.
        assert!(names.iter().enumerate().all(|(i, n)| !names[..i].contains(n)));
    }

    #[test]
    fn unique_names() {
        let ex = vec!["Ocean".to_string(), "Ocean 2".to_string()];
        assert_eq!(unique_name("Ocean", &ex), "Ocean 3");
        assert_eq!(unique_name("Lava", &ex), "Lava");
        assert_eq!(unique_name("  ", &ex), "Untitled");
    }

    #[test]
    fn preset_toml_round_trip() {
        for p in builtin_presets() {
            let s = toml::to_string(&p).unwrap();
            let back: Preset = toml::from_str(&s).unwrap();
            assert_eq!(back, p);
        }
    }
}
