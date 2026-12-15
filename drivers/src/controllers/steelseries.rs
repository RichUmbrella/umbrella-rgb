// SPDX-License-Identifier: GPL-2.0-or-later
//! SteelSeries Rival 3 mouse (USB HID).
//!
//! Ported from OpenRGB `Controllers/SteelSeriesController/SteelSeriesRival3Controller`,
//! GPL-2.0-or-later.

use crate::hid::HidDevice;
use crate::{fit_colors, mode_of, DriverError, RgbController};
use umbrella_core::{DeviceInfo, DeviceState, DeviceType, Mode, Rgb, Zone};

pub const ZONES: [&str; 4] = ["Front", "Middle", "Rear", "Logo"];
pub const EFFECT_SPECTRUM: u8 = 0x00;
pub const EFFECT_BREATHING_MIN: u8 = 0x03;
pub const EFFECT_DIRECT: u8 = 0x04;
pub const EFFECT_RAINBOW_BREATHING: u8 = 0x05;

/// Colour packet: [0x00, 0x05, 0x00, zone, R, G, B, brightness].
pub fn color_packet(zone: u8, c: Rgb, brightness: u8) -> [u8; 8] {
    [0x00, 0x05, 0x00, zone, c.r, c.g, c.b, brightness]
}

/// Effect packet: [0x00, 0x06, 0x00, effect].
pub fn effect_packet(effect: u8) -> [u8; 4] {
    [0x00, 0x06, 0x00, effect]
}

pub struct Rival3 {
    info: DeviceInfo,
    dev: Box<dyn HidDevice>,
}

impl Rival3 {
    pub fn open(dev: Box<dyn HidDevice>, id: String, name: &str, match_key: String) -> Result<Self, DriverError> {
        let info = DeviceInfo {
            id,
            name: name.to_string(),
            vendor: "SteelSeries".into(),
            kind: DeviceType::Mouse,
            location: format!("HID {}", dev.path().display()),
            driver: "SteelSeries Rival 3".into(),
            match_key: Some(match_key),
            zones: ZONES.iter().enumerate().map(|(i, n)| Zone::single_at(n, 0.5, 0.2 + 0.2 * i as f32)).collect(),
            // Effect values from OpenRGB SteelSeriesMouseController.h; breathing
            // speed is encoded as 0x03 - speed (0..2).
            modes: vec![
                Mode::simple("Direct", EFFECT_DIRECT as u32).per_led().brightness(0, 100).direct(),
                Mode::simple("Breathing", EFFECT_BREATHING_MIN as u32).per_led().brightness(0, 100).speed(0, 2),
                Mode::simple("Spectrum cycle", EFFECT_SPECTRUM as u32).brightness(0, 100),
                Mode::simple("Rainbow breathing", EFFECT_RAINBOW_BREATHING as u32).brightness(0, 100),
                Mode::simple("Off", 0x100),
            ],
            physical_x: 0.8,
            physical_y: 0.95,
            min_write_interval_ms: 16,
        };
        Ok(Rival3 { info, dev })
    }
}

impl RgbController for Rival3 {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }
    fn apply(&mut self, s: &DeviceState) -> Result<(), DriverError> {
        let m = mode_of(&self.info, s).clone();
        let b = m.brightness_from_percent(s.brightness) as u8;
        let off = m.value == 0x100;
        let colors = if off { vec![Rgb::BLACK; 4] } else { fit_colors(&s.colors, 4) };
        for (i, c) in colors.iter().enumerate() {
            self.dev.write(&color_packet(i as u8 + 1, *c, b))?;
        }
        let effect = if off {
            EFFECT_DIRECT
        } else if m.has_speed {
            m.value as u8 - m.speed_from_percent(s.speed) as u8
        } else {
            m.value as u8
        };
        self.dev.write(&effect_packet(effect))?;
        Ok(())
    }
    fn set_leds(&mut self, colors: &[Rgb]) -> Result<(), DriverError> {
        for (i, c) in fit_colors(colors, 4).iter().enumerate() {
            self.dev.write(&color_packet(i as u8 + 1, *c, 100))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn packets() {
        assert_eq!(color_packet(2, Rgb::new(9, 8, 7), 50), [0, 5, 0, 2, 9, 8, 7, 50]);
        assert_eq!(effect_packet(1), [0, 6, 0, 1]);
    }
}
