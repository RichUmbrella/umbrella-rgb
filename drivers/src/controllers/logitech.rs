// SPDX-License-Identifier: GPL-2.0-or-later
//! Logitech HID++ 2.0 devices with the RGB Effects feature (0x8070/0x8071).
//!
//! Ported from OpenRGB `Controllers/LogitechController/LogitechProtocolCommon`,
//! GPL-2.0-or-later.

use crate::hid::HidDevice;
use crate::{mode_of, DriverError, RgbController};
use std::time::Duration;
use umbrella_core::{ColorMode, DeviceInfo, DeviceState, DeviceType, Mode, Rgb, Zone};

pub const LONG: u8 = 0x11;
pub const DEVICE_INDEX: u8 = 0xFF;
pub const ROOT_GET_FEATURE: u8 = 0x01;
pub const PAGE_RGB_EFFECTS1: u16 = 0x8070;
pub const PAGE_RGB_EFFECTS2: u16 = 0x8071;
pub const FP8070_SET_EFFECT: u8 = 0x30;
pub const FP8071_SET_LED_EFFECT: u8 = 0x10;

pub const FX_OFF: u8 = 0x00;
pub const FX_ON: u8 = 0x01;
pub const FX_SPECTRUM: u8 = 0x03;
pub const FX_BREATHING: u8 = 0x0A;

/// 20-byte long request: report, device, feature index, command, 16 data bytes.
pub fn long_request(feature_index: u8, command: u8, data: &[u8]) -> [u8; 20] {
    let mut p = [0u8; 20];
    p[0] = LONG;
    p[1] = DEVICE_INDEX;
    p[2] = feature_index;
    p[3] = command;
    p[4..4 + data.len().min(16)].copy_from_slice(&data[..data.len().min(16)]);
    p
}

/// IRoot.getFeature(page): which index the device gives a feature page.
pub fn get_feature_request(page: u16) -> [u8; 20] {
    long_request(0x00, ROOT_GET_FEATURE, &[(page >> 8) as u8, page as u8])
}

/// Port of `logitech_device::setMode`.
pub fn set_mode_request(index: u8, fp8070: bool, zone: u8, fx: u8, speed: u16, c: Rgb, brightness: u8) -> [u8; 20] {
    let mut d = [0u8; 16];
    d[0] = zone;
    d[1] = fx;
    d[2] = c.r;
    d[3] = c.g;
    d[4] = c.b;
    d[12] = if fp8070 { 0x00 } else { 0x01 };
    let speed = speed.wrapping_mul(100);
    match fx {
        FX_SPECTRUM => {
            d[7] = (speed >> 8) as u8;
            d[8] = speed as u8;
            d[9] = brightness;
        }
        FX_BREATHING => {
            d[5] = (speed >> 8) as u8;
            d[6] = speed as u8;
            d[8] = brightness;
        }
        _ => {}
    }
    long_request(index, if fp8070 { FP8070_SET_EFFECT } else { FP8071_SET_LED_EFFECT }, &d)
}

pub struct LogitechHidpp {
    info: DeviceInfo,
    dev: Box<dyn HidDevice>,
    index: u8,
    fp8070: bool,
}

impl LogitechHidpp {
    pub fn open(mut dev: Box<dyn HidDevice>, id: String, name: &str, match_key: String) -> Result<Self, DriverError> {
        let mut found = None;
        for page in [PAGE_RGB_EFFECTS1, PAGE_RGB_EFFECTS2] {
            dev.write(&get_feature_request(page))?;
            let mut buf = [0u8; 64];
            for _ in 0..4 {
                let n = dev.read_timeout(&mut buf, Duration::from_millis(300))?;
                if n >= 5 && buf[0] == LONG && buf[2] == 0x00 && buf[4] != 0 {
                    found = Some((buf[4], page == PAGE_RGB_EFFECTS1));
                    break;
                }
                if n == 0 {
                    break;
                }
            }
            if found.is_some() {
                break;
            }
        }
        let Some((index, fp8070)) = found else {
            return Err(DriverError::Protocol("device has no HID++ RGB effects feature".into()));
        };
        let info = DeviceInfo {
            id,
            name: name.to_string(),
            vendor: "Logitech".into(),
            kind: DeviceType::Mouse,
            location: format!("HID {}", dev.path().display()),
            driver: "Logitech HID++".into(),
            match_key: Some(match_key),
            zones: vec![Zone::single_at("Primary", 0.5, 0.6), Zone::single_at("Logo", 0.5, 0.3)],
            modes: vec![
                Mode::simple("Static", FX_ON as u32).per_led().direct(),
                Mode::simple("Breathing", FX_BREATHING as u32).per_led().speed(20, 1).brightness(1, 100),
                Mode::simple("Spectrum cycle", FX_SPECTRUM as u32).speed(20, 1).brightness(1, 100),
                Mode::simple("Off", FX_OFF as u32),
            ],
            physical_x: 0.8,
            physical_y: 0.95,
            min_write_interval_ms: 50,
        };
        Ok(LogitechHidpp { info, dev, index, fp8070 })
    }

    fn send(&mut self, p: &[u8; 20]) -> Result<(), DriverError> {
        self.dev.write(p)?;
        let mut buf = [0u8; 64];
        let _ = self.dev.read_timeout(&mut buf, Duration::from_millis(100));
        Ok(())
    }
}

impl RgbController for LogitechHidpp {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn apply(&mut self, s: &DeviceState) -> Result<(), DriverError> {
        let m = mode_of(&self.info, s).clone();
        let speed = if m.has_speed { m.speed_from_percent(s.speed) as u16 } else { 0 };
        let b = if m.has_brightness { m.brightness_from_percent(s.brightness) as u8 } else { 100 };
        for z in 0..self.info.zones.len() {
            let c = if m.color_mode == ColorMode::PerLed { s.colors.get(z).copied().unwrap_or(Rgb::WHITE) } else { Rgb::BLACK };
            let p = set_mode_request(self.index, self.fp8070, z as u8, m.value as u8, speed, c, b);
            self.send(&p)?;
        }
        Ok(())
    }

    fn set_leds(&mut self, colors: &[Rgb]) -> Result<(), DriverError> {
        for z in 0..self.info.zones.len() {
            let c = colors.get(z).or(colors.last()).copied().unwrap_or_default();
            let p = set_mode_request(self.index, self.fp8070, z as u8, FX_ON, 0, c, 100);
            self.send(&p)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_mode_bytes() {
        let p = set_mode_request(0x0B, true, 1, FX_ON, 0, Rgb::new(1, 2, 3), 100);
        assert_eq!(&p[..9], &[0x11, 0xFF, 0x0B, 0x30, 1, 1, 1, 2, 3]);
        assert_eq!(p[16], 0x00);
        let p = set_mode_request(0x0B, false, 0, FX_BREATHING, 30, Rgb::RED, 80);
        // speed × 100 = 3000 = 0x0BB8 at data[5..7], brightness at data[8]
        assert_eq!(&p[9..13], &[0x0B, 0xB8, 0x00, 80]);
        assert_eq!(p[3], 0x10);
        assert_eq!(p[16], 0x01);
    }

    #[test]
    fn get_feature_bytes() {
        assert_eq!(&get_feature_request(0x8070)[..6], &[0x11, 0xFF, 0x00, 0x01, 0x80, 0x70]);
    }
}
