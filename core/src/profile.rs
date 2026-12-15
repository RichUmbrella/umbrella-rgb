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

pub fn builtin_presets() -> Vec<Preset> {
    let fx =
        |kind, speed, colors: Vec<Rgb>, direction| Look::Effect { effect: EffectConfig { kind, speed, direction, colors, synced: true } };
    vec![
        Preset::builtin("Static White", Look::Static { color: Rgb::WHITE }),
        Preset::builtin("Rainbow Wave", fx(EffectKind::Rainbow, 40, vec![], Direction::Right)),
        Preset::builtin(
            "Ocean",
            fx(EffectKind::Gradient, 30, vec![Rgb::new(0, 40, 120), Rgb::new(0, 160, 200), Rgb::new(0, 255, 180)], Direction::Right),
        ),
        Preset::builtin(
            "Sunset",
            fx(EffectKind::Gradient, 20, vec![Rgb::new(255, 60, 0), Rgb::new(255, 0, 90), Rgb::new(120, 0, 160)], Direction::Up),
        ),
        Preset::builtin("Breathing Red", fx(EffectKind::Breathing, 35, vec![Rgb::RED], Direction::Right)),
        Preset::builtin("Starry Night", fx(EffectKind::Starfield, 45, vec![Rgb::WHITE, Rgb::new(120, 160, 255)], Direction::Right)),
        Preset::builtin("Off", Look::Off),
    ]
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
