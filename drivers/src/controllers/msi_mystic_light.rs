// SPDX-License-Identifier: GPL-2.0-or-later
//! MSI Mystic Light motherboards (USB HID feature report 0x52, 162- and
//! 185-byte layouts).
//!
//! Ported from OpenRGB `Controllers/MSIMotherboardController`
//! (MSIMotherboardCommon.h, MSIMotherboard162/185Controller), GPL-2.0-or-later.
//! Per-LED (0x53) mode for JRAINBOW headers is not ported yet.

use crate::hid::HidDevice;
use crate::{fit_colors, mode_of, DriverError, RgbController};
use umbrella_core::{DeviceInfo, DeviceState, DeviceType, Mode, Rgb, Zone};

pub const REPORT_ID: u8 = 0x52;
pub const COLOR_FLAG_USE_CUSTOM: u8 = 1 << 7;
pub const BRIGHTNESS_SHIFT: u8 = 2;
pub const BRIGHTNESS_MASK: u8 = 0x1F << 2;
pub const SPEED_MASK: u8 = 0x03;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    L162,
    L185,
}

impl Layout {
    pub fn report_len(self) -> usize {
        match self {
            Layout::L162 => 162,
            Layout::L185 => 185,
        }
    }

    /// (name, byte offset of the 10-byte ZoneData) for each zone.
    pub fn zones(self) -> Vec<(&'static str, usize)> {
        match self {
            Layout::L162 => vec![
                ("JRGB 1", 1),
                ("JRAINBOW 1", 11),
                ("JCORSAIR", 21),
                ("Onboard", 41),
                ("Onboard 2", 51),
                ("Onboard 3", 61),
                ("Onboard 4", 71),
                ("Onboard 5", 81),
                ("Onboard 6", 91),
                ("Onboard 7", 101),
                ("Onboard 8", 111),
                ("Onboard 9", 121),
                ("Onboard 10", 131),
                ("Onboard 11", 141),
                ("JRGB 2", 151),
            ],
            Layout::L185 => vec![
                ("JRGB 1", 1),
                ("JPIPE 1", 11),
                ("JPIPE 2", 21),
                ("JRAINBOW 1", 31),
                ("JRAINBOW 2", 42),
                ("JCORSAIR", 53),
                ("Onboard", 74),
                ("Onboard 2", 84),
                ("Onboard 3", 94),
                ("Onboard 4", 104),
                ("Onboard 5", 114),
                ("Onboard 6", 124),
                ("Onboard 7", 134),
                ("Onboard 8", 144),
                ("Onboard 9", 154),
                ("Onboard 10", 164),
                ("JRGB 2", 174),
            ],
        }
    }
}

/// Write one zone's ZoneData {effect, R, G, B, speed|brightness, R2, G2, B2, color flags, pad}.
pub fn set_zone(pkt: &mut [u8], off: usize, effect: u8, c: Rgb, speed: u8, brightness: u8, rainbow: bool) {
    pkt[off] = effect;
    pkt[off + 1..off + 4].copy_from_slice(&[c.r, c.g, c.b]);
    pkt[off + 4] = ((brightness << BRIGHTNESS_SHIFT) & BRIGHTNESS_MASK) | (speed & SPEED_MASK);
    pkt[off + 5..off + 8].copy_from_slice(&[c.r, c.g, c.b]);
    pkt[off + 8] = if rainbow { pkt[off + 8] & !COLOR_FLAG_USE_CUSTOM } else { pkt[off + 8] | COLOR_FLAG_USE_CUSTOM };
}

pub fn modes() -> Vec<Mode> {
    let sb = |m: Mode| m.speed(0, 2).brightness(0, 10).savable();
    vec![
        Mode::simple("Static", 1).per_led().brightness(0, 10).savable().direct(),
        sb(Mode::simple("Breathing", 2).per_led()),
        sb(Mode::simple("Flashing", 3).per_led()),
        sb(Mode::simple("Double flash", 4).per_led()),
        sb(Mode::simple("Colour cycle", 22)),
        sb(Mode::simple("Rainbow", 25)),
        Mode::simple("Off", 0),
    ]
}

pub struct MysticLight {
    info: DeviceInfo,
    dev: Box<dyn HidDevice>,
    layout: Layout,
    packet: Vec<u8>,
}

impl MysticLight {
    pub fn open(mut dev: Box<dyn HidDevice>, id: String, name: &str, match_key: String) -> Result<Self, DriverError> {
        let mut buf = vec![0u8; 186];
        buf[0] = REPORT_ID;
        let n = dev.get_feature(&mut buf)?;
        let layout = match n {
            185 | 186 => Layout::L185,
            162 | 163 => Layout::L162,
            other => return Err(DriverError::Protocol(format!("unsupported Mystic Light report length {other}"))),
        };
        buf.truncate(layout.report_len());
        buf[0] = REPORT_ID;
        let zones = layout.zones().iter().enumerate().map(|(i, (n, _))| Zone::single_at(n, 0.1 + 0.8 * (i as f32) / 16.0, 0.3)).collect();
        let info = DeviceInfo {
            id,
            name: name.to_string(),
            vendor: "MSI".into(),
            kind: DeviceType::Motherboard,
            location: format!("HID {}", dev.path().display()),
            driver: "MSI Mystic Light".into(),
            match_key: Some(match_key),
            zones,
            modes: modes(),
            physical_x: 0.4,
            physical_y: 0.35,
            min_write_interval_ms: 50,
        };
        Ok(MysticLight { info, dev, layout, packet: buf })
    }

    fn send(&mut self, save: bool) -> Result<(), DriverError> {
        let last = self.packet.len() - 1;
        self.packet[last] = save as u8;
        self.dev.send_feature(&self.packet)?;
        Ok(())
    }
}

impl RgbController for MysticLight {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn apply(&mut self, s: &DeviceState) -> Result<(), DriverError> {
        let m = mode_of(&self.info, s).clone();
        let colors = fit_colors(&s.colors, self.info.led_count());
        let speed = m.speed_from_percent(s.speed) as u8;
        let brightness = if m.has_brightness { m.brightness_from_percent(s.brightness) as u8 } else { 10 };
        let rainbow = m.color_mode == umbrella_core::ColorMode::None && m.value != 0;
        for (i, (_, off)) in self.layout.zones().into_iter().enumerate() {
            set_zone(&mut self.packet, off, m.value as u8, colors[i], speed, brightness, rainbow);
        }
        self.send(false)
    }

    fn set_leds(&mut self, colors: &[Rgb]) -> Result<(), DriverError> {
        let colors = fit_colors(colors, self.info.led_count());
        for (i, (_, off)) in self.layout.zones().into_iter().enumerate() {
            set_zone(&mut self.packet, off, 1, colors[i], 0, 10, false);
        }
        self.send(false)
    }

    fn save_to_device(&mut self) -> Result<(), DriverError> {
        self.send(true)
    }

    fn supports_save(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zone_data_layout() {
        // From MSIMotherboardCommon.h: speedAndBrightnessFlags packs brightness
        // in bits 2..6 and speed in bits 0..1; USE_CUSTOM_COLOR is bit 7.
        let mut p = vec![0u8; 162];
        set_zone(&mut p, 41, 1, Rgb::new(1, 2, 3), 2, 10, false);
        assert_eq!(&p[41..51], &[1, 1, 2, 3, (10 << 2) | 2, 1, 2, 3, 0x80, 0]);
        set_zone(&mut p, 41, 25, Rgb::BLACK, 0, 5, true);
        assert_eq!(p[49] & 0x80, 0);
    }

    #[test]
    fn offsets_match_struct_comments() {
        // Offsets are the // comments in FeaturePacket_162 / _185.
        assert_eq!(Layout::L162.zones().last().unwrap().1, 151);
        assert_eq!(Layout::L185.zones().last().unwrap().1, 174);
        assert_eq!(Layout::L185.zones()[5], ("JCORSAIR", 53));
    }
}
