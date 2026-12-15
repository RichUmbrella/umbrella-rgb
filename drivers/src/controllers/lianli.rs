// SPDX-License-Identifier: GPL-2.0-or-later
//! Lian Li Uni Hub (original, USB vendor control transfers).
//!
//! Ported from OpenRGB `Controllers/LianLiController/LianLiUniHubController`,
//! GPL-2.0-or-later.

use crate::usb::UsbControl;
use crate::{fit_colors, mode_of, DriverError, RgbController};
use umbrella_core::{DeviceInfo, DeviceState, DeviceType, Mode, Rgb, Zone};

pub const CHANNELS: usize = 4;
pub const LEDS_PER_CHANNEL: usize = 64; // 0x40
pub const REQUEST_OUT: u8 = 0x80;
pub const MODE_STATIC: u8 = 0x01;
pub const MODE_BREATHING: u8 = 0x02;
pub const MODE_RAINBOW: u8 = 0x05;

pub struct ChannelAddrs {
    pub action: u16,
    pub commit: u16,
    pub mode: u16,
    pub speed: u16,
    pub direction: u16,
    pub brightness: u16,
}

pub const ADDRS: [ChannelAddrs; CHANNELS] = [
    ChannelAddrs { action: 0xe300, commit: 0xe02f, mode: 0xe021, speed: 0xe022, direction: 0xe023, brightness: 0xe029 },
    ChannelAddrs { action: 0xe3c0, commit: 0xe03f, mode: 0xe031, speed: 0xe032, direction: 0xe033, brightness: 0xe039 },
    ChannelAddrs { action: 0xe480, commit: 0xe04f, mode: 0xe041, speed: 0xe042, direction: 0xe043, brightness: 0xe049 },
    ChannelAddrs { action: 0xe540, commit: 0xe05f, mode: 0xe051, speed: 0xe052, direction: 0xe053, brightness: 0xe059 },
];

/// The hub wants 192 bytes of colours per channel in R, B, G order.
pub fn color_block(colors: &[Rgb]) -> [u8; 192] {
    let mut b = [0u8; 192];
    for (i, c) in colors.iter().take(LEDS_PER_CHANNEL).enumerate() {
        b[i * 3..i * 3 + 3].copy_from_slice(&[c.r, c.b, c.g]);
    }
    b
}

/// Speed 0 = fastest .. 4 = slowest; brightness 0 = brightest .. 3, 8 = off.
pub fn speed_byte(pct: u8) -> u8 {
    4 - (pct.min(100) as u16 * 4 / 100) as u8
}
pub fn brightness_byte(pct: u8) -> u8 {
    match pct {
        0 => 0x08,
        1..=25 => 0x03,
        26..=50 => 0x02,
        51..=75 => 0x01,
        _ => 0x00,
    }
}

/// The control transfers for one channel (wIndex, data), in OpenRGB order.
pub fn channel_transfers(ch: usize, mode: u8, colors: &[Rgb], speed: u8, brightness: u8) -> Vec<(u16, Vec<u8>)> {
    let a = &ADDRS[ch];
    vec![
        (a.action, color_block(colors).to_vec()),
        (a.mode, vec![mode]),
        (a.speed, vec![speed]),
        (a.direction, vec![0]),
        (a.brightness, vec![brightness]),
        (a.commit, vec![0x01]),
    ]
}

pub struct UniHub {
    info: DeviceInfo,
    dev: Box<dyn UsbControl>,
}

impl UniHub {
    pub fn open(dev: Box<dyn UsbControl>, id: String, name: &str, location: String, match_key: String) -> Self {
        let zones = (0..CHANNELS).map(|c| Zone::linear(&format!("Channel {}", c + 1), 16, 0.2 + 0.2 * c as f32)).collect();
        let info = DeviceInfo {
            id,
            name: name.to_string(),
            vendor: "Lian Li".into(),
            kind: DeviceType::Fan,
            location,
            driver: "Lian Li Uni Hub".into(),
            match_key: Some(match_key),
            zones,
            modes: vec![
                Mode::simple("Static", MODE_STATIC as u32).per_led().brightness(0, 100).direct(),
                Mode::simple("Breathing", MODE_BREATHING as u32).per_led().speed(0, 100).brightness(0, 100),
                Mode::simple("Rainbow", MODE_RAINBOW as u32).speed(0, 100).brightness(0, 100),
                Mode::simple("Off", 0x100),
            ],
            physical_x: 0.85,
            physical_y: 0.5,
            min_write_interval_ms: 50,
        };
        UniHub { info, dev }
    }

    fn write(&mut self, mode: u8, colors: &[Rgb], speed: u8, brightness: u8) -> Result<(), DriverError> {
        let colors = fit_colors(colors, self.info.led_count());
        for ch in 0..CHANNELS {
            for (idx, data) in channel_transfers(ch, mode, &colors[self.info.zone_range(ch)], speed, brightness) {
                self.dev.control_out(REQUEST_OUT, 0, idx, &data)?;
            }
        }
        Ok(())
    }
}

impl RgbController for UniHub {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }
    fn apply(&mut self, s: &DeviceState) -> Result<(), DriverError> {
        let m = mode_of(&self.info, s).clone();
        if m.value == 0x100 {
            return self.write(MODE_STATIC, &[Rgb::BLACK], 0, 0x08);
        }
        self.write(m.value as u8, &s.colors, speed_byte(s.speed), brightness_byte(s.brightness))
    }
    fn set_leds(&mut self, colors: &[Rgb]) -> Result<(), DriverError> {
        self.write(MODE_STATIC, colors, 0, 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rbg_order_and_addresses() {
        let b = color_block(&[Rgb::new(1, 2, 3)]);
        assert_eq!(&b[..3], &[1, 3, 2]);
        let t = channel_transfers(1, MODE_STATIC, &[Rgb::RED], 0, 0);
        assert_eq!(t[0].0, 0xe3c0);
        assert_eq!(t[0].1.len(), 192);
        assert_eq!(t.last().unwrap(), &(0xe03f, vec![1]));
    }

    #[test]
    fn speed_and_brightness_bytes() {
        assert_eq!(speed_byte(0), 4);
        assert_eq!(speed_byte(100), 0);
        assert_eq!(brightness_byte(0), 8);
        assert_eq!(brightness_byte(100), 0);
    }
}
