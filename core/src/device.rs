// SPDX-License-Identifier: GPL-2.0-or-later
//! The device model: device → zones → LEDs, each device with a list of modes.

use crate::color::Rgb;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceType {
    Motherboard,
    Dram,
    Gpu,
    Cooler,
    LedStrip,
    Keyboard,
    Mouse,
    Mousemat,
    Headset,
    HeadsetStand,
    Fan,
    Case,
    Unknown,
}

impl DeviceType {
    pub fn label(self) -> &'static str {
        match self {
            DeviceType::Motherboard => "Motherboard",
            DeviceType::Dram => "Memory",
            DeviceType::Gpu => "Graphics card",
            DeviceType::Cooler => "Cooler",
            DeviceType::LedStrip => "LED strip",
            DeviceType::Keyboard => "Keyboard",
            DeviceType::Mouse => "Mouse",
            DeviceType::Mousemat => "Mouse mat",
            DeviceType::Headset => "Headset",
            DeviceType::HeadsetStand => "Headset stand",
            DeviceType::Fan => "Fan",
            DeviceType::Case => "Case",
            DeviceType::Unknown => "Device",
        }
    }

    /// Map an OpenRGB `device_type` integer.
    pub fn from_openrgb(v: i32) -> Self {
        match v {
            0 => DeviceType::Motherboard,
            1 => DeviceType::Dram,
            2 => DeviceType::Gpu,
            3 => DeviceType::Cooler,
            4 => DeviceType::LedStrip,
            5 => DeviceType::Keyboard,
            6 => DeviceType::Mouse,
            7 => DeviceType::Mousemat,
            8 => DeviceType::Headset,
            9 => DeviceType::HeadsetStand,
            12 => DeviceType::Fan,
            14 => DeviceType::Case,
            _ => DeviceType::Unknown,
        }
    }
}

/// Where a device's colours come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorMode {
    /// The mode takes no colours (rainbow, colour cycle...).
    None,
    /// One colour per LED (the device's LED colour array).
    PerLed,
    /// A short list of colours specific to the mode.
    ModeSpecific,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mode {
    pub name: String,
    /// Hardware value sent to the controller.
    pub value: u32,
    pub color_mode: ColorMode,
    pub has_speed: bool,
    pub has_brightness: bool,
    pub has_direction: bool,
    /// Device can store this mode in its own flash.
    pub can_save: bool,
    /// Direct per-LED control suited to software effects.
    pub is_direct: bool,
    pub speed_min: u32,
    pub speed_max: u32,
    pub brightness_min: u32,
    pub brightness_max: u32,
    pub colors_min: u32,
    pub colors_max: u32,
}

impl Mode {
    /// A plain mode with no speed, brightness or colours.
    pub fn simple(name: &str, value: u32) -> Self {
        Mode {
            name: name.to_string(),
            value,
            color_mode: ColorMode::None,
            has_speed: false,
            has_brightness: false,
            has_direction: false,
            can_save: false,
            is_direct: false,
            speed_min: 0,
            speed_max: 0,
            brightness_min: 0,
            brightness_max: 0,
            colors_min: 0,
            colors_max: 0,
        }
    }

    pub fn per_led(mut self) -> Self {
        self.color_mode = ColorMode::PerLed;
        self
    }

    pub fn mode_colors(mut self, min: u32, max: u32) -> Self {
        self.color_mode = ColorMode::ModeSpecific;
        self.colors_min = min;
        self.colors_max = max;
        self
    }

    pub fn speed(mut self, min: u32, max: u32) -> Self {
        self.has_speed = true;
        self.speed_min = min;
        self.speed_max = max;
        self
    }

    pub fn brightness(mut self, min: u32, max: u32) -> Self {
        self.has_brightness = true;
        self.brightness_min = min;
        self.brightness_max = max;
        self
    }

    pub fn direction(mut self) -> Self {
        self.has_direction = true;
        self
    }

    pub fn savable(mut self) -> Self {
        self.can_save = true;
        self
    }

    pub fn direct(mut self) -> Self {
        self.is_direct = true;
        self
    }

    /// Map a 0..=100 UI percentage to this mode's speed range.
    /// Handles inverted ranges (some controllers use 0 = fastest).
    pub fn speed_from_percent(&self, pct: u8) -> u32 {
        map_percent(pct, self.speed_min, self.speed_max)
    }

    pub fn brightness_from_percent(&self, pct: u8) -> u32 {
        map_percent(pct, self.brightness_min, self.brightness_max)
    }
}

/// Linear map of 0..=100 onto `[from, to]`, where `to` may be below `from`.
pub fn map_percent(pct: u8, from: u32, to: u32) -> u32 {
    let pct = pct.min(100) as f64 / 100.0;
    let v = from as f64 + (to as f64 - from as f64) * pct;
    v.round() as u32
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ZoneType {
    Single,
    Linear,
    Matrix,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Led {
    pub name: String,
    /// Position on the device picture, normalised to 0..=1.
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Zone {
    pub name: String,
    pub kind: ZoneType,
    pub leds: Vec<Led>,
}

impl Zone {
    /// A zone of `count` LEDs laid out in a horizontal line at height `y`.
    pub fn linear(name: &str, count: usize, y: f32) -> Self {
        let leds = (0..count)
            .map(|i| Led {
                name: if count == 1 { name.to_string() } else { format!("{name} {}", i + 1) },
                x: if count == 1 { 0.5 } else { (i as f32 + 0.5) / count as f32 },
                y,
            })
            .collect();
        Zone { name: name.to_string(), kind: if count == 1 { ZoneType::Single } else { ZoneType::Linear }, leds }
    }

    /// A ring of LEDs (fans) centred at (cx, cy) with radius r.
    pub fn ring(name: &str, count: usize, cx: f32, cy: f32, r: f32) -> Self {
        let leds = (0..count)
            .map(|i| {
                let a = i as f32 / count as f32 * std::f32::consts::TAU;
                Led { name: format!("{name} {}", i + 1), x: cx + r * a.cos(), y: cy + r * a.sin() }
            })
            .collect();
        Zone { name: name.to_string(), kind: ZoneType::Linear, leds }
    }

    /// A single-LED zone placed at (x, y).
    pub fn single_at(name: &str, x: f32, y: f32) -> Self {
        Zone { name: name.to_string(), kind: ZoneType::Single, leds: vec![Led { name: name.to_string(), x, y }] }
    }
}

/// Static description of a device. Built by a driver at detection time.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeviceInfo {
    /// Stable identifier, e.g. `fusion2-gpu:0000:03:00.0:0x73`.
    pub id: String,
    pub name: String,
    pub vendor: String,
    pub kind: DeviceType,
    /// Human readable location: `I2C /dev/i2c-5 0x73`, `HID /dev/hidraw3`.
    pub location: String,
    /// Driver name ("Gigabyte RGB Fusion 2 GPU", "OpenRGB").
    pub driver: String,
    /// Key used to detect duplicates between native drivers and OpenRGB
    /// (e.g. `usb:1b1c:0c0b` or `pci:1002:7550:1458:242e`).
    pub match_key: Option<String>,
    pub zones: Vec<Zone>,
    pub modes: Vec<Mode>,
    /// Where the device sits in the case for synced effects (0..=1).
    pub physical_x: f32,
    pub physical_y: f32,
    /// Minimum milliseconds between writes the controller can take.
    pub min_write_interval_ms: u32,
}

impl DeviceInfo {
    pub fn led_count(&self) -> usize {
        self.zones.iter().map(|z| z.leds.len()).sum()
    }

    /// Index of the first mode flagged as direct, or the first per-LED mode.
    pub fn direct_mode(&self) -> Option<usize> {
        self.modes.iter().position(|m| m.is_direct).or_else(|| self.modes.iter().position(|m| m.color_mode == ColorMode::PerLed))
    }

    pub fn mode_index(&self, name: &str) -> Option<usize> {
        self.modes.iter().position(|m| m.name.eq_ignore_ascii_case(name))
    }

    /// Flat iterator over (zone index, led) pairs.
    pub fn leds(&self) -> impl Iterator<Item = (usize, &Led)> {
        self.zones.iter().enumerate().flat_map(|(zi, z)| z.leds.iter().map(move |l| (zi, l)))
    }

    /// Range of flat LED indices belonging to zone `zi`.
    pub fn zone_range(&self, zi: usize) -> std::ops::Range<usize> {
        let start: usize = self.zones[..zi].iter().map(|z| z.leds.len()).sum();
        start..start + self.zones[zi].leds.len()
    }

    /// A default state for this device: first mode, mid speed, full brightness, white.
    pub fn default_state(&self) -> DeviceState {
        let mode = self.direct_mode().unwrap_or(0);
        let m = self.modes.get(mode);
        DeviceState {
            mode,
            speed: 50,
            brightness: 100,
            direction_reverse: false,
            colors: vec![Rgb::WHITE; self.led_count()],
            mode_colors: m.map(|m| vec![Rgb::WHITE; m.colors_min.max(1) as usize]).unwrap_or_default(),
        }
    }
}

/// The adjustable state of one device. Speed and brightness are stored as
/// UI percentages and mapped to each mode's range by the driver.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeviceState {
    pub mode: usize,
    /// 0..=100
    pub speed: u8,
    /// 0..=100
    pub brightness: u8,
    #[serde(default)]
    pub direction_reverse: bool,
    pub colors: Vec<Rgb>,
    #[serde(default)]
    pub mode_colors: Vec<Rgb>,
}

impl DeviceState {
    /// Make the state valid for `info` (LED count changed, mode removed...).
    pub fn fit_to(&mut self, info: &DeviceInfo) {
        let n = info.led_count();
        let fill = self.colors.last().copied().unwrap_or(Rgb::WHITE);
        self.colors.resize(n, fill);
        if self.mode >= info.modes.len() {
            self.mode = info.direct_mode().unwrap_or(0);
        }
        self.speed = self.speed.min(100);
        self.brightness = self.brightness.min(100);
        if let Some(m) = info.modes.get(self.mode) {
            if m.color_mode == ColorMode::ModeSpecific {
                let min = m.colors_min.max(1) as usize;
                let max = m.colors_max.max(1) as usize;
                let fill = self.mode_colors.first().copied().unwrap_or(Rgb::WHITE);
                if self.mode_colors.len() < min {
                    self.mode_colors.resize(min, fill);
                }
                self.mode_colors.truncate(max);
            }
        }
    }

    pub fn set_all(&mut self, c: Rgb) {
        self.colors.iter_mut().for_each(|x| *x = c);
        self.mode_colors.iter_mut().for_each(|x| *x = c);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> DeviceInfo {
        DeviceInfo {
            id: "t".into(),
            name: "Test".into(),
            vendor: "V".into(),
            kind: DeviceType::Gpu,
            location: "mock".into(),
            driver: "mock".into(),
            match_key: None,
            zones: vec![Zone::linear("A", 3, 0.5), Zone::single_at("B", 0.1, 0.1)],
            modes: vec![Mode::simple("Static", 1).per_led().brightness(0, 99), Mode::simple("Shift", 6).mode_colors(1, 8).speed(0, 5)],
            physical_x: 0.5,
            physical_y: 0.5,
            min_write_interval_ms: 0,
        }
    }

    #[test]
    fn zone_ranges_and_counts() {
        let d = sample();
        assert_eq!(d.led_count(), 4);
        assert_eq!(d.zone_range(0), 0..3);
        assert_eq!(d.zone_range(1), 3..4);
        assert_eq!(d.direct_mode(), Some(0));
    }

    #[test]
    fn percent_mapping_handles_inverted_ranges() {
        assert_eq!(map_percent(0, 0, 99), 0);
        assert_eq!(map_percent(100, 0, 99), 99);
        assert_eq!(map_percent(50, 0, 0x63), 50);
        // ENE: 4 = slowest, 0 = fastest
        assert_eq!(map_percent(0, 4, 0), 4);
        assert_eq!(map_percent(100, 4, 0), 0);
    }

    #[test]
    fn fit_to_repairs_state() {
        let d = sample();
        let mut s =
            DeviceState { mode: 9, speed: 200, brightness: 150, direction_reverse: false, colors: vec![Rgb::RED], mode_colors: vec![] };
        s.fit_to(&d);
        assert_eq!(s.colors.len(), 4);
        assert_eq!(s.colors[3], Rgb::RED);
        assert_eq!(s.mode, 0);
        assert_eq!((s.speed, s.brightness), (100, 100));
        s.mode = 1;
        s.fit_to(&d);
        assert_eq!(s.mode_colors.len(), 1);
    }
}
