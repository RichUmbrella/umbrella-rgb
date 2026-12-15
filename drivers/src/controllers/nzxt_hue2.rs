// SPDX-License-Identifier: GPL-2.0-or-later
//! NZXT Hue 2, Smart Device V2, RGB & Fan Controller, Kraken X3 (USB HID,
//! legacy 64-byte protocol).
//!
//! Ported from OpenRGB `Controllers/NZXTHue2Controller`, GPL-2.0-or-later.

use crate::hid::HidDevice;
use crate::{fit_colors, mode_of, DriverError, RgbController};
use umbrella_core::{DeviceInfo, DeviceState, DeviceType, Mode, Rgb, Zone};

pub type Packet = [u8; 64];
pub const MAX_LEDS: usize = 40;

/// Port of `SendDirect`: group 0 holds LEDs 0..20, group 1 the rest. GRB order.
pub fn direct_packet(channel: u8, group: u8, colors: &[Rgb]) -> Packet {
    let mut p = [0u8; 64];
    p[0] = 0x22;
    p[1] = 0x10 | group;
    p[2] = 1 << channel;
    p[3] = 0;
    for (i, c) in colors.iter().take(20).enumerate() {
        p[4 + i * 3..7 + i * 3].copy_from_slice(&[c.g, c.r, c.b]);
    }
    p
}

/// Port of `SendApply` (bytes as produced by OpenRGB).
pub fn apply_packet(channel: u8) -> Packet {
    let mut p = [0u8; 64];
    p[..16].copy_from_slice(&[0x22, 0xA0, 1 << channel, 0x00, 0x01, 0x00, 0x00, 0x28, 0x00, 0x00, 0x80, 0x00, 0x32, 0x00, 0x00, 0x01]);
    p
}

pub fn channel_packets(channel: u8, colors: &[Rgb]) -> Vec<Packet> {
    let colors = &colors[..colors.len().min(MAX_LEDS)];
    let mut v = vec![direct_packet(channel, 0, &colors[..colors.len().min(20)])];
    if colors.len() > 20 {
        v.push(direct_packet(channel, 1, &colors[20..]));
    }
    v.push(apply_packet(channel));
    v
}

pub struct NzxtHue2 {
    info: DeviceInfo,
    dev: Box<dyn HidDevice>,
    channels: u8,
}

impl NzxtHue2 {
    pub fn open(dev: Box<dyn HidDevice>, id: String, name: &str, channels: u8, match_key: String) -> Result<Self, DriverError> {
        let zones = (0..channels).map(|c| Zone::linear(&format!("Channel {}", c + 1), MAX_LEDS, 0.2 + 0.2 * c as f32)).collect();
        let info = DeviceInfo {
            id,
            name: name.to_string(),
            vendor: "NZXT".into(),
            kind: DeviceType::LedStrip,
            location: format!("HID {}", dev.path().display()),
            driver: "NZXT Hue 2".into(),
            match_key: Some(match_key),
            zones,
            modes: vec![Mode::simple("Direct", 0).per_led().direct(), Mode::simple("Off", 1)],
            physical_x: 0.8,
            physical_y: 0.3,
            min_write_interval_ms: 20,
        };
        Ok(NzxtHue2 { info, dev, channels })
    }
}

impl RgbController for NzxtHue2 {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }
    fn apply(&mut self, s: &DeviceState) -> Result<(), DriverError> {
        if mode_of(&self.info, s).name == "Off" {
            return self.set_leds(&[Rgb::BLACK]);
        }
        self.set_leds(&s.colors)
    }
    fn set_leds(&mut self, colors: &[Rgb]) -> Result<(), DriverError> {
        let colors = fit_colors(colors, self.info.led_count());
        for ch in 0..self.channels {
            for p in channel_packets(ch, &colors[self.info.zone_range(ch as usize)]) {
                self.dev.write(&p)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controllers::testutil::{reference_sections, Recorder};

    #[test]
    fn matches_openrgb_reference() {
        let reference = reference_sections(include_str!("../../tests/reference/nzxt_hue2.txt"), &["25 LEDs on channel 1"]);
        let mut rec = Recorder::default();
        rec.section("25 LEDs on channel 1");
        let cols: Vec<Rgb> = (0..25u8).map(|i| Rgb::new(i, 0x80, 255 - i)).collect();
        rec.hid_writes(&channel_packets(1, &cols).iter().map(|p| p.to_vec()).collect::<Vec<_>>());
        assert_eq!(rec.blocks(), reference);
    }
}
