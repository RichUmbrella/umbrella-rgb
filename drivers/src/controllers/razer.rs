// SPDX-License-Identifier: GPL-2.0-or-later
//! Razer Chroma devices (USB HID feature reports, 90-byte Razer report + CRC).
//!
//! Ported from OpenRGB `Controllers/RazerController` (which in turn credits
//! OpenRazer), GPL-2.0-or-later. Extended and linear matrix devices are
//! supported; per-device tables come from `drivers/devices/usb.toml`.

use crate::hid::HidDevice;
use crate::tables::UsbEntry;
use crate::{fit_colors, mode_of, DriverError, RgbController};
use umbrella_core::{ColorMode, DeviceInfo, DeviceState, DeviceType, Led, Mode, Rgb, Zone, ZoneType};

pub const REPORT_LEN: usize = 91;
pub const VARSTORE: u8 = 0x01;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Matrix {
    Extended,
    Linear,
    Standard,
}

/// Port of `razer_create_report` + `razer_calculate_crc`.
pub fn report(tid: u8, class: u8, id: u8, size: u8, args: &[u8]) -> [u8; REPORT_LEN] {
    let mut r = [0u8; REPORT_LEN];
    r[0] = 0; // report id
    r[1] = 0; // status
    r[2] = tid;
    // remaining packets [3..5], protocol type [5]
    r[6] = size;
    r[7] = class;
    r[8] = id;
    r[9..9 + args.len().min(80)].copy_from_slice(&args[..args.len().min(80)]);
    r[89] = crc(&r);
    r
}

pub fn crc(r: &[u8; REPORT_LEN]) -> u8 {
    r[3..89].iter().fold(0u8, |a, b| a ^ b)
}

pub fn static_extended(tid: u8, led: u8, c: Rgb) -> [u8; REPORT_LEN] {
    report(tid, 0x0F, 0x02, 0x09, &[VARSTORE, led, 0x01, 0, 0, 0x01, c.r, c.g, c.b])
}
pub fn spectrum_extended(tid: u8, led: u8) -> [u8; REPORT_LEN] {
    report(tid, 0x0F, 0x02, 0x06, &[VARSTORE, led, 0x03])
}
pub fn custom_mode_extended(tid: u8) -> [u8; REPORT_LEN] {
    report(tid, 0x0F, 0x02, 0x0C, &[0x00, 0x00, 0x08])
}
pub fn brightness_extended(tid: u8, led: u8, b: u8) -> [u8; REPORT_LEN] {
    report(tid, 0x0F, 0x04, 0x03, &[VARSTORE, led, b])
}
pub fn frame_extended(tid: u8, row: u8, start: u8, stop: u8, rgb: &[u8]) -> [u8; REPORT_LEN] {
    let row_len = ((stop - start + 1) as usize) * 3;
    let mut args = vec![0u8, 0, row, start, stop];
    args.extend_from_slice(&rgb[..row_len.min(rgb.len())]);
    report(tid, 0x0F, 0x03, (row_len + 5) as u8, &args)
}
pub fn frame_linear(tid: u8, start: u8, stop: u8, rgb: &[u8]) -> [u8; REPORT_LEN] {
    let mut args = vec![start, stop];
    args.extend_from_slice(&rgb[..((stop - start + 1) as usize * 3).min(rgb.len())]);
    report(tid, 0x03, 0x0C, 0x32, &args)
}
/// Standard matrix (older devices): static via 0x03/0x0A.
pub fn static_standard(tid: u8, c: Rgb) -> [u8; REPORT_LEN] {
    report(tid, 0x03, 0x0A, 0x04, &[0x06, c.r, c.g, c.b])
}
pub fn custom_mode_standard(tid: u8) -> [u8; REPORT_LEN] {
    report(tid, 0x03, 0x0A, 0x02, &[0x05, VARSTORE])
}
pub fn brightness_standard(tid: u8, led: u8, b: u8) -> [u8; REPORT_LEN] {
    report(tid, 0x03, 0x03, 0x03, &[VARSTORE, led, b])
}

pub struct Razer {
    info: DeviceInfo,
    dev: Box<dyn HidDevice>,
    tid: u8,
    led_id: u8,
    matrix: Matrix,
    rows: u8,
    cols: u8,
    in_custom: bool,
}

impl Razer {
    pub fn open(dev: Box<dyn HidDevice>, id: String, e: &UsbEntry, match_key: String) -> Result<Self, DriverError> {
        let matrix = match e.matrix.as_deref() {
            Some("linear") => Matrix::Linear,
            Some("standard") => Matrix::Standard,
            _ => Matrix::Extended,
        };
        let rows = e.rows.unwrap_or(1).max(1);
        let cols = e.cols.unwrap_or(1).max(1);
        let kind = match e.kind.as_deref() {
            Some("keyboard") => DeviceType::Keyboard,
            Some("mouse") => DeviceType::Mouse,
            Some("mousemat") => DeviceType::Mousemat,
            Some("headset") => DeviceType::Headset,
            Some("headset_stand") => DeviceType::HeadsetStand,
            Some("led_strip") => DeviceType::LedStrip,
            _ => DeviceType::Unknown,
        };
        let leds = (0..rows as usize)
            .flat_map(|r| {
                (0..cols as usize).map(move |c| Led {
                    name: format!("LED {},{}", r + 1, c + 1),
                    x: (c as f32 + 0.5) / cols as f32,
                    y: (r as f32 + 0.5) / rows as f32,
                })
            })
            .collect();
        let zone = Zone { name: "Lighting".into(), kind: if rows > 1 { ZoneType::Matrix } else { ZoneType::Linear }, leds };
        let modes = vec![
            Mode::simple("Direct", 0).per_led().direct().brightness(0, 255),
            Mode::simple("Static", 1).mode_colors(1, 1).brightness(0, 255).savable(),
            Mode::simple("Spectrum cycle", 2).brightness(0, 255).savable(),
            Mode::simple("Off", 3),
        ];
        let info = DeviceInfo {
            id,
            name: e.name.clone(),
            vendor: "Razer".into(),
            kind,
            location: format!("HID {}", dev.path().display()),
            driver: "Razer Chroma".into(),
            match_key: Some(match_key),
            zones: vec![zone],
            modes,
            physical_x: 0.5,
            physical_y: 0.95,
            min_write_interval_ms: 16,
        };
        Ok(Razer {
            info,
            dev,
            tid: e.transaction_id.unwrap_or(0x1F),
            led_id: e.led_id.unwrap_or(0x05),
            matrix,
            rows,
            cols,
            in_custom: false,
        })
    }

    fn send(&mut self, r: &[u8; REPORT_LEN]) -> Result<(), DriverError> {
        self.dev.send_feature(r)?;
        Ok(())
    }

    fn brightness(&mut self, b: u8) -> Result<(), DriverError> {
        let r = match self.matrix {
            Matrix::Extended => brightness_extended(self.tid, self.led_id, b),
            _ => brightness_standard(self.tid, self.led_id, b),
        };
        self.send(&r)
    }

    pub fn frame_reports(&self, colors: &[Rgb]) -> Vec<[u8; REPORT_LEN]> {
        let colors = fit_colors(colors, self.rows as usize * self.cols as usize);
        let mut out = Vec::new();
        for row in 0..self.rows {
            let start = row as usize * self.cols as usize;
            let rgb: Vec<u8> = colors[start..start + self.cols as usize].iter().flat_map(|c| [c.r, c.g, c.b]).collect();
            out.push(match self.matrix {
                Matrix::Extended => frame_extended(self.tid, row, 0, self.cols - 1, &rgb),
                _ => frame_linear(self.tid, 0, self.cols - 1, &rgb),
            });
        }
        out
    }
}

impl RgbController for Razer {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn apply(&mut self, s: &DeviceState) -> Result<(), DriverError> {
        let m = mode_of(&self.info, s).clone();
        let b = m.brightness_from_percent(s.brightness) as u8;
        self.in_custom = false;
        match m.name.as_str() {
            "Direct" => {
                self.brightness(b)?;
                self.set_leds(&s.colors)?;
            }
            "Static" | "Off" => {
                let c = if m.name == "Off" {
                    Rgb::BLACK
                } else if m.color_mode == ColorMode::ModeSpecific {
                    s.mode_colors.first().copied().unwrap_or(Rgb::WHITE)
                } else {
                    Rgb::WHITE
                };
                let r = match self.matrix {
                    Matrix::Extended => static_extended(self.tid, self.led_id, c),
                    _ => static_standard(self.tid, c),
                };
                self.send(&r)?;
                if m.name != "Off" {
                    self.brightness(b)?;
                }
            }
            _ => {
                let r = spectrum_extended(self.tid, self.led_id);
                self.send(&r)?;
                self.brightness(b)?;
            }
        }
        Ok(())
    }

    fn set_leds(&mut self, colors: &[Rgb]) -> Result<(), DriverError> {
        for r in self.frame_reports(colors) {
            self.send(&r)?;
        }
        if !self.in_custom {
            let r = match self.matrix {
                Matrix::Extended => custom_mode_extended(self.tid),
                _ => custom_mode_standard(self.tid),
            };
            self.send(&r)?;
            self.in_custom = true;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controllers::testutil::{reference_blocks, Recorder};

    #[test]
    fn matches_openrgb_reference() {
        let reference = reference_blocks(include_str!("../../tests/reference/razer.txt"));
        let mut rec = Recorder::default();
        let mut add = |t: &str, r: [u8; REPORT_LEN]| {
            rec.section(t);
            rec.raw("RZR", 0, &r);
        };
        add("static extended matrix, backlight, red", static_extended(0x3F, 0x05, Rgb::RED));
        add("spectrum cycle extended", spectrum_extended(0x3F, 0x05));
        add("custom mode extended", custom_mode_extended(0x3F));
        add("brightness extended 0x80", brightness_extended(0x3F, 0x05, 0x80));
        let rgb = [1, 2, 3, 4, 5, 6, 7, 8, 9];
        add("custom frame row 2 cols 0..2", frame_extended(0x3F, 2, 0, 2, &rgb));
        add("custom frame linear 0..2 (tid 1F)", frame_linear(0x1F, 0, 2, &rgb));
        assert_eq!(rec.blocks(), reference);
    }
}
