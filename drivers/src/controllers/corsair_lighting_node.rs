// SPDX-License-Identifier: GPL-2.0-or-later
//! Corsair Lighting Node Core/Pro, Commander Pro, LS100 (USB HID).
//!
//! Ported from OpenRGB `Controllers/CorsairLightingNodeController`, GPL-2.0-or-later.

use crate::hid::HidDevice;
use crate::{fit_colors, mode_of, DriverError, RgbController};
use std::time::{Duration, Instant};
use umbrella_core::{DeviceInfo, DeviceState, DeviceType, Mode, Rgb, Zone};

pub const PKT_FIRMWARE: u8 = 0x02;
pub const PKT_DIRECT: u8 = 0x32;
pub const PKT_COMMIT: u8 = 0x33;
pub const PKT_PORT_STATE: u8 = 0x38;
pub const PKT_BRIGHTNESS: u8 = 0x39;
pub const PORT_SOFTWARE: u8 = 0x02;
pub const LEDS_PER_CHANNEL: usize = 40;

pub type Packet = [u8; 65];

fn pkt(head: &[u8]) -> Packet {
    let mut p = [0u8; 65];
    p[1..=head.len()].copy_from_slice(head);
    p
}

pub fn firmware_request() -> Packet {
    pkt(&[PKT_FIRMWARE])
}

/// Port of `SetChannelLEDs`: port state, then R/G/B planes in 50-LED chunks, commit.
pub fn channel_packets(channel: u8, colors: &[Rgb]) -> Vec<Packet> {
    let mut v = vec![pkt(&[PKT_PORT_STATE, channel, PORT_SOFTWARE])];
    for (chunk_i, chunk) in colors.chunks(50).enumerate() {
        let start = (chunk_i * 50) as u8;
        for (plane, f) in [|c: &Rgb| c.r, |c: &Rgb| c.g, |c: &Rgb| c.b].iter().enumerate() {
            let mut p = pkt(&[PKT_DIRECT, channel, start, chunk.len() as u8, plane as u8]);
            for (i, c) in chunk.iter().enumerate() {
                p[6 + i] = f(c);
            }
            v.push(p);
        }
    }
    v.push(pkt(&[PKT_COMMIT, 0xFF]));
    v
}

pub struct CorsairLightingNode {
    info: DeviceInfo,
    dev: Box<dyn HidDevice>,
    channels: u8,
    last_colors: Vec<Rgb>,
    last_write: Instant,
}

impl CorsairLightingNode {
    pub fn open(mut dev: Box<dyn HidDevice>, id: String, name: &str, channels: u8, match_key: String) -> Result<Self, DriverError> {
        dev.write(&firmware_request())?;
        let mut buf = [0u8; 65];
        let _ = dev.read_timeout(&mut buf, Duration::from_millis(300));
        let zones = (0..channels).map(|c| Zone::linear(&format!("Channel {}", c + 1), LEDS_PER_CHANNEL, 0.3 + 0.4 * c as f32)).collect();
        let info = DeviceInfo {
            id,
            name: name.to_string(),
            vendor: "Corsair".into(),
            kind: DeviceType::LedStrip,
            location: format!("HID {}", dev.path().display()),
            driver: "Corsair Lighting Node".into(),
            match_key: Some(match_key),
            zones,
            modes: vec![Mode::simple("Direct", 0).per_led().direct(), Mode::simple("Off", 1)],
            physical_x: 0.8,
            physical_y: 0.5,
            min_write_interval_ms: 20,
        };
        Ok(CorsairLightingNode { info, dev, channels, last_colors: Vec::new(), last_write: Instant::now() })
    }
}

impl RgbController for CorsairLightingNode {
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
            let r = self.info.zone_range(ch as usize);
            for p in channel_packets(ch, &colors[r]) {
                self.dev.write(&p)?;
            }
        }
        self.last_colors = colors;
        self.last_write = Instant::now();
        Ok(())
    }

    fn debug_info(&mut self) -> Option<String> {
        // The node falls back to its rainbow after ~20 s without updates;
        // the app's keep-alive re-sends the last frame (see DeviceManager).
        Some(format!("Corsair Lighting Node, {} channels, last write {:?} ago", self.channels, self.last_write.elapsed()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controllers::testutil::{reference_blocks, Recorder};

    #[test]
    fn matches_openrgb_reference() {
        let reference = reference_blocks(include_str!("../../tests/reference/corsair_lighting_node.txt"));
        let mut rec = Recorder::default();
        rec.hid_writes(&[firmware_request().to_vec()]);
        rec.section("3 LEDs channel 1");
        let cols = [Rgb::new(0x10, 0x20, 0x30), Rgb::new(0x40, 0x50, 0x60), Rgb::new(0x70, 0x80, 0x90)];
        rec.hid_writes(&channel_packets(1, &cols).iter().map(|p| p.to_vec()).collect::<Vec<_>>());
        assert_eq!(rec.blocks(), reference);
    }

    #[test]
    fn long_strip_is_chunked() {
        let p = channel_packets(0, &vec![Rgb::WHITE; 120]);
        assert_eq!(p.len(), 1 + 3 * 3 + 1);
        assert_eq!(p[7][3], 100); // third chunk starts at LED 100
    }
}
