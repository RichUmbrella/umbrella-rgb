// SPDX-License-Identifier: GPL-2.0-or-later
//! RGB memory on the motherboard SMBus: ENE (ASUS Aura DRAM, G.Skill Trident Z
//! RGB and others), Corsair Vengeance RGB, Kingston Fury.
//!
//! Ported from OpenRGB `ENESMBusController`, `CorsairVengeanceController` and
//! `KingstonFuryDRAMController`, GPL-2.0-or-later.
//!
//! These drivers only ever receive an `I2cDevice` after the user confirmed in
//! Settings which kit is installed (see `detect::ram`), because nothing on a
//! RAM address can be identified without writing a register pointer first.

use crate::i2c::I2cDevice;
use crate::{fit_colors, mode_of, DriverError, RgbController};
use std::thread::sleep;
use std::time::Duration;
use umbrella_core::{DeviceInfo, DeviceState, DeviceType, Mode, Rgb, Zone};

// ---------------- ENE ----------------

pub const ENE_REG_DEVICE_NAME: u16 = 0x1000;
pub const ENE_REG_CONFIG_TABLE: u16 = 0x1C00;
pub const ENE_REG_COLORS_DIRECT: u16 = 0x8000;
pub const ENE_REG_COLORS_EFFECT: u16 = 0x8010;
pub const ENE_REG_DIRECT: u16 = 0x8020;
pub const ENE_REG_MODE: u16 = 0x8021;
pub const ENE_REG_SPEED: u16 = 0x8022;
pub const ENE_REG_DIRECTION: u16 = 0x8023;
pub const ENE_REG_APPLY: u16 = 0x80A0;
pub const ENE_REG_COLORS_DIRECT_V2: u16 = 0x8100;
pub const ENE_REG_COLORS_EFFECT_V2: u16 = 0x8160;
pub const ENE_APPLY: u8 = 0x01;
pub const ENE_SAVE: u8 = 0xAA;

/// One ENE SMBus operation, so the sequence can be tested without a bus.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EneOp {
    /// write_word_data(0x00, byte-swapped register)
    Select(u16),
    /// write_byte_data(0x01, value)
    Byte(u8),
    /// write_block_data(0x03, data)
    Block(Vec<u8>),
}

pub fn ene_write(reg: u16, val: u8) -> Vec<EneOp> {
    vec![EneOp::Select(reg), EneOp::Byte(val)]
}

/// Port of `SetMode`: mode, speed, direction, apply.
pub fn ene_mode(mode: u8, speed: u8, direction: u8) -> Vec<EneOp> {
    [
        ene_write(ENE_REG_MODE, mode),
        ene_write(ENE_REG_SPEED, speed),
        ene_write(ENE_REG_DIRECTION, direction),
        ene_write(ENE_REG_APPLY, ENE_APPLY),
    ]
    .concat()
}

/// Port of `SetAllColorsDirect`/`Effect` (R, B, G order, 3-byte blocks max 32).
pub fn ene_colors(reg: u16, colors: &[Rgb], apply: bool) -> Vec<EneOp> {
    let buf: Vec<u8> = colors.iter().flat_map(|c| [c.r, c.b, c.g]).collect();
    let mut v = Vec::new();
    for (i, chunk) in buf.chunks(3).enumerate() {
        v.push(EneOp::Select(reg + (i * 3) as u16));
        v.push(EneOp::Block(chunk.to_vec()));
    }
    if apply {
        v.extend(ene_write(ENE_REG_APPLY, ENE_APPLY));
    }
    v
}

fn run_ene(dev: &I2cDevice, ops: &[EneOp]) -> Result<(), DriverError> {
    for op in ops {
        match op {
            EneOp::Select(reg) => dev.write_word_data(0x00, reg.swap_bytes())?,
            EneOp::Byte(v) => dev.write_byte_data(0x01, *v)?,
            EneOp::Block(d) => {
                if dev.write_block_data(0x03, d).is_err() {
                    for b in d {
                        dev.write_byte_data(0x01, *b)?;
                    }
                }
            }
        }
    }
    Ok(())
}

fn ene_read(dev: &I2cDevice, reg: u16) -> Result<u8, DriverError> {
    dev.write_word_data(0x00, reg.swap_bytes())?;
    dev.read_byte_data(0x81)
}

pub fn ene_modes() -> Vec<Mode> {
    let s = |m: Mode| m.speed(4, 0).direction().savable();
    vec![
        Mode::simple("Direct", 0xFFFF).per_led().direct(),
        Mode::simple("Off", 0).savable(),
        Mode::simple("Static", 1).per_led().savable(),
        s(Mode::simple("Breathing", 2).per_led()),
        s(Mode::simple("Flashing", 3).per_led()),
        s(Mode::simple("Spectrum cycle", 4)),
        s(Mode::simple("Rainbow", 5)),
        s(Mode::simple("Chase fade", 7).per_led()),
        s(Mode::simple("Chase", 9).per_led()),
        s(Mode::simple("Random flicker", 13)),
    ]
}

/// True for the device names ENE DRAM controllers report ("LED-0116", "DIMM_LED-0102", "AUDA0-…", "AUMA0-…").
pub fn is_ene_version(v: &str) -> bool {
    ["LED-", "DIMM_LED", "AUDA", "AUMA"].iter().any(|p| v.starts_with(p))
}

pub struct EneDram {
    info: DeviceInfo,
    dev: I2cDevice,
    direct_reg: u16,
    effect_reg: u16,
    in_direct: bool,
}

impl EneDram {
    pub fn open(dev: I2cDevice, id: String, slot_name: &str, default_leds: u8) -> Result<Self, DriverError> {
        let name: Vec<u8> = (0..16).map(|i| ene_read(&dev, ENE_REG_DEVICE_NAME + i).unwrap_or(0)).collect();
        let version = String::from_utf8_lossy(&name).trim_end_matches('\0').to_string();
        // Only drive chips that name themselves as an ENE controller (versions listed in OpenRGB's
        // ENESMBusController); anything else at this address must never get lighting writes.
        if !is_ene_version(&version) {
            return Err(DriverError::Protocol(format!("no ENE lighting controller at 0x{:02X} (it reported {:?})", dev.addr(), version)));
        }
        let v2 = version.starts_with("AUDA") || version.starts_with("AUMA");
        let leds = ene_read(&dev, ENE_REG_CONFIG_TABLE + 0x02).ok().filter(|n| (1..=15).contains(n)).unwrap_or(default_leds);
        let info = DeviceInfo {
            id,
            name: format!("Memory ({slot_name})"),
            vendor: "ENE".into(),
            kind: DeviceType::Dram,
            location: format!("SMBus {} 0x{:02X}", dev.bus_path().display(), dev.addr()),
            driver: format!("ENE SMBus DRAM ({version})"),
            match_key: Some(format!("smbus:{}:{:02x}", dev.bus_name(), dev.addr())),
            zones: vec![Zone::linear("DRAM", leds as usize, 0.5)],
            modes: ene_modes(),
            physical_x: 0.62 + 0.03 * (dev.addr() & 7) as f32,
            physical_y: 0.25,
            min_write_interval_ms: 30,
        };
        let (direct_reg, effect_reg) =
            if v2 { (ENE_REG_COLORS_DIRECT_V2, ENE_REG_COLORS_EFFECT_V2) } else { (ENE_REG_COLORS_DIRECT, ENE_REG_COLORS_EFFECT) };
        Ok(EneDram { info, dev, direct_reg, effect_reg, in_direct: false })
    }
}

impl RgbController for EneDram {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }
    fn apply(&mut self, s: &DeviceState) -> Result<(), DriverError> {
        let m = mode_of(&self.info, s).clone();
        let colors = fit_colors(&s.colors, self.info.led_count());
        if m.is_direct {
            return self.set_leds(&colors);
        }
        self.in_direct = false;
        run_ene(&self.dev, &ene_write(ENE_REG_DIRECT, 0))?;
        run_ene(&self.dev, &ene_colors(self.effect_reg, &colors, true))?;
        let speed = if m.has_speed { m.speed_from_percent(s.speed) as u8 } else { 2 };
        run_ene(&self.dev, &ene_mode(m.value as u8, speed, s.direction_reverse as u8))
    }
    fn set_leds(&mut self, colors: &[Rgb]) -> Result<(), DriverError> {
        if !self.in_direct {
            run_ene(&self.dev, &[ene_write(ENE_REG_DIRECT, 1), ene_write(ENE_REG_APPLY, ENE_APPLY)].concat())?;
            self.in_direct = true;
        }
        let colors = fit_colors(colors, self.info.led_count());
        run_ene(&self.dev, &ene_colors(self.direct_reg, &colors, false))
    }
    fn save_to_device(&mut self) -> Result<(), DriverError> {
        run_ene(&self.dev, &ene_write(ENE_REG_APPLY, ENE_SAVE))
    }
    fn supports_save(&self) -> bool {
        true
    }
}

// ---------------- Corsair Vengeance RGB ----------------

pub const VENGEANCE_FADE_TIME: u8 = 0xA4;
pub const VENGEANCE_MODE: u8 = 0xA6;
pub const VENGEANCE_RED: u8 = 0xB0;
pub const VENGEANCE_GREEN: u8 = 0xB1;
pub const VENGEANCE_BLUE: u8 = 0xB2;

/// Port of `CorsairVengeanceController::SetLEDColor`: (cmd, value) pairs.
pub fn vengeance_color(c: Rgb) -> [(u8, u8); 5] {
    [(VENGEANCE_FADE_TIME, 0), (VENGEANCE_RED, c.r), (VENGEANCE_GREEN, c.g), (VENGEANCE_BLUE, c.b), (VENGEANCE_MODE, 0)]
}

pub struct CorsairVengeance {
    info: DeviceInfo,
    dev: I2cDevice,
}

impl CorsairVengeance {
    pub fn open(dev: I2cDevice, id: String, slot_name: &str) -> Self {
        let info = DeviceInfo {
            id,
            name: format!("Corsair Vengeance RGB ({slot_name})"),
            vendor: "Corsair".into(),
            kind: DeviceType::Dram,
            location: format!("SMBus {} 0x{:02X}", dev.bus_path().display(), dev.addr()),
            driver: "Corsair Vengeance RGB".into(),
            match_key: Some(format!("smbus:{}:{:02x}", dev.bus_name(), dev.addr())),
            zones: vec![Zone::single_at("DRAM", 0.5, 0.5)],
            modes: vec![Mode::simple("Static", 0).per_led().direct(), Mode::simple("Off", 1)],
            physical_x: 0.62 + 0.03 * (dev.addr() & 7) as f32,
            physical_y: 0.25,
            min_write_interval_ms: 30,
        };
        CorsairVengeance { info, dev }
    }
}

impl RgbController for CorsairVengeance {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }
    fn apply(&mut self, s: &DeviceState) -> Result<(), DriverError> {
        let c = if mode_of(&self.info, s).name == "Off" { Rgb::BLACK } else { s.colors.first().copied().unwrap_or(Rgb::WHITE) };
        self.set_leds(&[c])
    }
    fn set_leds(&mut self, colors: &[Rgb]) -> Result<(), DriverError> {
        for (cmd, v) in vengeance_color(colors.first().copied().unwrap_or_default()) {
            self.dev.write_byte_data(cmd, v)?;
        }
        Ok(())
    }
}

// ---------------- Kingston Fury ----------------

pub const FURY_REG_APPLY: u8 = 0x08;
pub const FURY_REG_MODE: u8 = 0x09;
pub const FURY_REG_BRIGHTNESS: u8 = 0x20;
pub const FURY_REG_BASE_RED: u8 = 0x50;
pub const FURY_BEGIN: u8 = 0x53;
pub const FURY_END: u8 = 0x44;
pub const FURY_MODE_STATIC: u8 = 0x00;

/// Static colours for every LED: begin, mode, brightness, per-LED RGB, apply.
pub fn fury_static(colors: &[Rgb], brightness: u8) -> Vec<(u8, u8)> {
    let mut v = vec![(FURY_REG_APPLY, FURY_BEGIN), (FURY_REG_MODE, FURY_MODE_STATIC), (FURY_REG_BRIGHTNESS, brightness)];
    for (i, c) in colors.iter().enumerate() {
        let base = FURY_REG_BASE_RED + (i as u8) * 3;
        v.extend([(base, c.r), (base + 1, c.g), (base + 2, c.b)]);
    }
    v.push((FURY_REG_APPLY, FURY_END));
    v
}

pub struct KingstonFury {
    info: DeviceInfo,
    dev: I2cDevice,
}

impl KingstonFury {
    pub fn open(dev: I2cDevice, id: String, slot_name: &str, leds: u8) -> Self {
        let info = DeviceInfo {
            id,
            name: format!("Kingston Fury ({slot_name})"),
            vendor: "Kingston".into(),
            kind: DeviceType::Dram,
            location: format!("SMBus {} 0x{:02X}", dev.bus_path().display(), dev.addr()),
            driver: "Kingston Fury DRAM".into(),
            match_key: Some(format!("smbus:{}:{:02x}", dev.bus_name(), dev.addr())),
            zones: vec![Zone::linear("DRAM", leds as usize, 0.5)],
            modes: vec![Mode::simple("Static", 0).per_led().brightness(0, 100).direct(), Mode::simple("Off", 1)],
            physical_x: 0.62 + 0.03 * (dev.addr() & 7) as f32,
            physical_y: 0.25,
            min_write_interval_ms: 60,
        };
        KingstonFury { info, dev }
    }

    fn write(&self, ops: &[(u8, u8)]) -> Result<(), DriverError> {
        for (i, (reg, v)) in ops.iter().enumerate() {
            self.dev.write_byte_data(*reg, *v)?;
            // OpenRGB waits 10 ms after begin/apply.
            if i == 0 || i == ops.len() - 1 {
                sleep(Duration::from_millis(10));
            }
        }
        Ok(())
    }
}

impl RgbController for KingstonFury {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }
    fn apply(&mut self, s: &DeviceState) -> Result<(), DriverError> {
        let m = mode_of(&self.info, s).clone();
        let n = self.info.led_count();
        if m.name == "Off" {
            return self.write(&fury_static(&vec![Rgb::BLACK; n], 0));
        }
        self.write(&fury_static(&fit_colors(&s.colors, n), m.brightness_from_percent(s.brightness) as u8))
    }
    fn set_leds(&mut self, colors: &[Rgb]) -> Result<(), DriverError> {
        self.write(&fury_static(&fit_colors(colors, self.info.led_count()), 100))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ene_version_check() {
        assert!(is_ene_version("AUDA0-E6K5-0101"));
        assert!(is_ene_version("DIMM_LED-0102"));
        assert!(is_ene_version("LED-0116"));
        assert!(!is_ene_version(""));
        assert!(!is_ene_version("\u{ff}\u{ff}"));
    }

    #[test]
    fn ene_mode_sequence() {
        // SetMode writes MODE, SPEED, DIRECTION, then APPLY = 1.
        let ops = ene_mode(2, 4, 1);
        assert_eq!(
            ops,
            vec![
                EneOp::Select(0x8021),
                EneOp::Byte(2),
                EneOp::Select(0x8022),
                EneOp::Byte(4),
                EneOp::Select(0x8023),
                EneOp::Byte(1),
                EneOp::Select(0x80A0),
                EneOp::Byte(1)
            ]
        );
    }

    #[test]
    fn ene_colours_are_rbg() {
        let ops = ene_colors(0x8000, &[Rgb::new(1, 2, 3), Rgb::new(4, 5, 6)], false);
        assert_eq!(ops, vec![EneOp::Select(0x8000), EneOp::Block(vec![1, 3, 2]), EneOp::Select(0x8003), EneOp::Block(vec![4, 6, 5])]);
        // register is sent byte-swapped in the word write
        assert_eq!(0x8021u16.swap_bytes(), 0x2180);
    }

    #[test]
    fn vengeance_sequence() {
        assert_eq!(vengeance_color(Rgb::new(1, 2, 3)), [(0xA4, 0), (0xB0, 1), (0xB1, 2), (0xB2, 3), (0xA6, 0)]);
    }

    #[test]
    fn fury_sequence() {
        let v = fury_static(&[Rgb::new(1, 2, 3)], 80);
        assert_eq!(v.first(), Some(&(0x08, 0x53)));
        assert_eq!(v.last(), Some(&(0x08, 0x44)));
        assert!(v.contains(&(0x50, 1)) && v.contains(&(0x52, 3)));
    }
}
