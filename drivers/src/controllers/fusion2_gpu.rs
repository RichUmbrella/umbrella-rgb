// SPDX-License-Identifier: GPL-2.0-or-later
//! Gigabyte RGB Fusion 2 GPU controller (I2C, 8-byte commands).
//!
//! Ported from OpenRGB `Controllers/GigabyteRGBFusion2GPUController`
//! (GigabyteRGBFusion2GPUController.cpp, RGBController_GigabyteRGBFusion2GPU.cpp
//! and the detector), GPL-2.0-or-later. Thank you, OpenRGB contributors.

use crate::i2c::{readonly_dump, I2cDevice, I2cProbe};
use crate::{fit_colors, mode_of, DriverError, RgbController};
use umbrella_core::{DeviceInfo, DeviceState, DeviceType, Mode, Rgb, Zone};

pub const REG_COLOR: u8 = 0x40;
pub const REG_MODE: u8 = 0x88;
pub const REG_COLOR_LEFT_MID: u8 = 0xB0;
pub const REG_COLOR_RIGHT: u8 = 0xB1;
pub const CMD_SAVE: u8 = 0xAA;
pub const CMD_IDENTIFY: u8 = 0xAB;

pub const MODE_STATIC: u8 = 0x01;
pub const MODE_BREATHING: u8 = 0x02;
pub const MODE_COLOR_CYCLE: u8 = 0x03;
pub const MODE_FLASHING: u8 = 0x04;
pub const MODE_GRADIENT: u8 = 0x05;
pub const MODE_COLOR_SHIFT: u8 = 0x06;
pub const MODE_WAVE: u8 = 0x07;
pub const MODE_DUAL_FLASHING: u8 = 0x08;
pub const MODE_TRICOLOR: u8 = 0x0B;
/// Not a hardware value: "Off" is sent as static black.
pub const MODE_OFF: u32 = 0x100;

pub const SPEED_MIN: u32 = 0x00;
pub const SPEED_MAX: u32 = 0x05;
pub const BRIGHTNESS_MIN: u32 = 0x00;
pub const BRIGHTNESS_MAX: u32 = 0x63;
pub const NUM_ZONES: usize = 5;

/// Per-zone settings, mirroring OpenRGB's `fusion2_config`.
#[derive(Clone, Copy, Debug, Default)]
pub struct ZoneConfig {
    pub brightness: u8,
    pub colors: [Rgb; 8],
    pub number_of_colors: u8,
    pub speed: u8,
}

/// Pure packet builder. Keeps the per-zone colour memory OpenRGB uses: the
/// left/middle zones share one register, so writing zone 0 also re-sends
/// zone 1's last colour.
#[derive(Clone, Debug, Default)]
pub struct Protocol {
    zone_color: [Rgb; 4],
}

impl Protocol {
    fn mode_packet(zone: u8, mode: u8, cfg: &ZoneConfig, flag: u8) -> [u8; 8] {
        [REG_MODE, mode, cfg.speed, cfg.brightness, flag, zone + 1, 0, 0]
    }

    fn set_mode(&mut self, zone: u8, mode: u8, cfg: &ZoneConfig, flag: u8) -> Vec<[u8; 8]> {
        if (zone as usize) < 4 {
            self.zone_color[zone as usize] = cfg.colors[0];
        }
        let p1 = Self::mode_packet(zone, mode, cfg, flag);
        let zc = self.zone_color;
        let p2 = match zone {
            0 | 1 => [REG_COLOR_LEFT_MID, mode, zc[0].r, zc[0].g, zc[0].b, zc[1].r, zc[1].g, zc[1].b],
            2 => [REG_COLOR_RIGHT, mode, zc[2].r, zc[2].g, zc[2].b, 0, 0, 0],
            _ => {
                let c = cfg.colors[0];
                [REG_COLOR, c.r, c.g, c.b, zone + 1, 0, 0, 0]
            }
        };
        vec![p1, p2]
    }

    fn color_banks(zone: u8, mode: u8, cfg: &ZoneConfig) -> Vec<[u8; 8]> {
        let bank = 0xB0u8.wrapping_add(zone.wrapping_mul(4));
        (0..4u8)
            .map(|i| {
                let a = cfg.colors[(i * 2) as usize];
                let b = cfg.colors[(i * 2 + 1) as usize];
                [bank + i, mode, a.r, a.g, a.b, b.r, b.g, b.b]
            })
            .collect()
    }

    /// Port of `RGBFusion2GPUController::SetZone`.
    pub fn set_zone(&mut self, zone: u8, mode: u8, cfg: ZoneConfig) -> Vec<[u8; 8]> {
        let mut cfg = cfg;
        match mode {
            MODE_STATIC | MODE_FLASHING | MODE_DUAL_FLASHING | MODE_WAVE => self.set_mode(zone, mode, &cfg, 0),
            MODE_BREATHING => {
                cfg.brightness = BRIGHTNESS_MAX as u8;
                self.set_mode(zone, mode, &cfg, 0)
            }
            MODE_COLOR_CYCLE => vec![Self::mode_packet(zone, mode, &cfg, 0)],
            MODE_GRADIENT => self.set_mode(zone, mode, &cfg, 0x08),
            MODE_COLOR_SHIFT => {
                let mut v = vec![Self::mode_packet(zone, mode, &cfg, cfg.number_of_colors)];
                v.extend(Self::color_banks(zone, mode, &cfg));
                v
            }
            MODE_TRICOLOR => {
                let mut v = vec![Self::mode_packet(zone, mode, &cfg, 0x08)];
                v.extend(Self::color_banks(zone, mode, &cfg));
                v
            }
            _ => Vec::new(),
        }
    }

    pub fn save() -> [u8; 8] {
        [CMD_SAVE, 0, 0, 0, 0, 0, 0, 0]
    }

    pub fn identify() -> [u8; 8] {
        [CMD_IDENTIFY, 0, 0, 0, 0, 0, 0, 0]
    }

    /// OpenRGB's acceptance test for the identify reply: starts with 0xAB and
    /// is not an all-0xAB echo (DDC/EDID style buses mirror the command).
    pub fn identify_ok(reply: &[u8; 4]) -> bool {
        reply[0] == CMD_IDENTIFY && !(reply[1] == 0xAB && reply[2] == 0xAB && reply[3] == 0xAB)
    }
}

pub fn modes() -> Vec<Mode> {
    let b = |m: Mode| m.brightness(BRIGHTNESS_MIN, BRIGHTNESS_MAX).savable();
    let s = |m: Mode| m.speed(SPEED_MIN, SPEED_MAX);
    vec![
        b(Mode::simple("Static", MODE_STATIC as u32).per_led()).direct(),
        s(Mode::simple("Breathing", MODE_BREATHING as u32).per_led()).savable(),
        b(s(Mode::simple("Flashing", MODE_FLASHING as u32).per_led())),
        b(s(Mode::simple("Double flash", MODE_DUAL_FLASHING as u32).per_led())),
        b(s(Mode::simple("Colour cycle", MODE_COLOR_CYCLE as u32))),
        b(s(Mode::simple("Gradient", MODE_GRADIENT as u32).per_led())),
        b(s(Mode::simple("Wave", MODE_WAVE as u32))),
        b(s(Mode::simple("Colour shift", MODE_COLOR_SHIFT as u32).mode_colors(1, 8))),
        b(s(Mode::simple("Tricolour", MODE_TRICOLOR as u32).mode_colors(1, 3))),
        Mode::simple("Off", MODE_OFF),
    ]
}

pub fn build_info(id: String, name: &str, location: String, match_key: Option<String>) -> DeviceInfo {
    let zones = (0..NUM_ZONES).map(|i| Zone::single_at(&format!("Zone {}", i + 1), 0.15 + i as f32 * 0.175, 0.5)).collect();
    DeviceInfo {
        id,
        name: name.to_string(),
        vendor: "Gigabyte".into(),
        kind: DeviceType::Gpu,
        location,
        driver: "Gigabyte RGB Fusion 2 GPU".into(),
        match_key,
        zones,
        modes: modes(),
        physical_x: 0.5,
        physical_y: 0.55,
        min_write_interval_ms: 30,
    }
}

/// Configs for every zone from a device state, like OpenRGB's DeviceUpdateLEDs.
pub fn zone_configs(info: &DeviceInfo, s: &DeviceState) -> (u8, Vec<ZoneConfig>) {
    let m = mode_of(info, s);
    let off = m.value == MODE_OFF;
    let mode = if off { MODE_STATIC } else { m.value as u8 };
    let brightness = if off {
        0
    } else if m.has_brightness {
        m.brightness_from_percent(s.brightness) as u8
    } else {
        BRIGHTNESS_MAX as u8
    };
    let speed = if m.has_speed { m.speed_from_percent(s.speed) as u8 } else { 2 };
    let colors = fit_colors(&s.colors, NUM_ZONES);
    let cfgs = (0..NUM_ZONES)
        .map(|z| {
            let mut c = ZoneConfig { brightness, speed, ..Default::default() };
            c.colors[0] = if off { Rgb::BLACK } else { colors[z] };
            if m.color_mode == umbrella_core::ColorMode::ModeSpecific {
                let n = s.mode_colors.len().min(m.colors_max as usize).min(8);
                for (i, mc) in s.mode_colors.iter().take(n).enumerate() {
                    c.colors[i] = *mc;
                }
                c.number_of_colors = n as u8;
            }
            c
        })
        .collect();
    (mode, cfgs)
}

pub struct Fusion2Gpu {
    info: DeviceInfo,
    dev: I2cDevice,
    probe: I2cProbe,
    proto: Protocol,
    identify_reply: [u8; 4],
}

impl Fusion2Gpu {
    /// Run OpenRGB's identify handshake on an already table-identified address.
    /// Returns `None` if the reply is not a Fusion 2 controller.
    pub fn open(info: DeviceInfo, dev: I2cDevice, probe: I2cProbe) -> Result<Option<Self>, DriverError> {
        dev.write(&Protocol::identify())?;
        let mut reply = [0u8; 4];
        dev.read(&mut reply)?;
        if !Protocol::identify_ok(&reply) {
            log::info!("{}: 0x{:02X} identify reply {:02X?} is not Fusion 2", dev.bus_name(), dev.addr(), reply);
            return Ok(None);
        }
        Ok(Some(Fusion2Gpu { info, dev, probe, proto: Protocol::default(), identify_reply: reply }))
    }

    fn send(&self, pkts: &[[u8; 8]]) -> Result<(), DriverError> {
        for p in pkts {
            self.dev.write(p)?;
        }
        Ok(())
    }
}

impl RgbController for Fusion2Gpu {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn apply(&mut self, s: &DeviceState) -> Result<(), DriverError> {
        let (mode, cfgs) = zone_configs(&self.info, s);
        for (z, c) in cfgs.into_iter().enumerate() {
            let pkts = self.proto.set_zone(z as u8, mode, c);
            self.send(&pkts)?;
        }
        Ok(())
    }

    fn set_leds(&mut self, colors: &[Rgb]) -> Result<(), DriverError> {
        let colors = fit_colors(colors, NUM_ZONES);
        for (z, c) in colors.into_iter().enumerate() {
            let mut cfg = ZoneConfig { brightness: BRIGHTNESS_MAX as u8, speed: 2, ..Default::default() };
            cfg.colors[0] = c;
            let pkts = self.proto.set_zone(z as u8, MODE_STATIC, cfg);
            self.send(&pkts)?;
        }
        Ok(())
    }

    fn save_to_device(&mut self) -> Result<(), DriverError> {
        self.dev.write(&Protocol::save())
    }

    fn supports_save(&self) -> bool {
        true
    }

    fn debug_info(&mut self) -> Option<String> {
        Some(format!(
            "Gigabyte RGB Fusion 2 GPU (8-byte protocol)\nIdentified by: {}\nIdentify reply: {:02X?}\n\n{}",
            self.dev.identification().reason(),
            self.identify_reply,
            readonly_dump(&self.probe)
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controllers::testutil::{reference_blocks, Recorder};

    /// Replays the exact calls of tools/openrgb-reference/gpu.cpp and compares
    /// with the bytes OpenRGB's own code produced.
    #[test]
    fn matches_openrgb_reference() {
        let reference = reference_blocks(include_str!("../../tests/reference/fusion2_gpu.txt"));
        let mut p = Protocol::default();
        let mut rec = Recorder::default();
        let rgb = |r, g, b| Rgb::new(r, g, b);
        let mut z = ZoneConfig { speed: 2, brightness: 0x63, ..Default::default() };
        let cols = [rgb(0xFF, 0, 0), rgb(0, 0xFF, 0), rgb(0, 0, 0xFF), rgb(0x11, 0x22, 0x33), rgb(0x44, 0x55, 0x66)];
        rec.section("static");
        for (i, c) in cols.iter().enumerate() {
            z.colors[0] = *c;
            rec.i2c(0x73, &p.set_zone(i as u8, MODE_STATIC, z));
        }
        rec.section("breathing speed 5 brightness 0x20 (forced max)");
        z.speed = 5;
        z.brightness = 0x20;
        z.colors[0] = rgb(0xFF, 0x80, 0);
        rec.i2c(0x73, &p.set_zone(0, MODE_BREATHING, z));
        rec.section("color cycle");
        z.speed = 0;
        z.brightness = 0x40;
        rec.i2c(0x73, &p.set_zone(1, MODE_COLOR_CYCLE, z));
        rec.section("gradient");
        z.speed = 3;
        z.brightness = 0x63;
        z.colors[0] = rgb(1, 2, 3);
        rec.i2c(0x73, &p.set_zone(2, MODE_GRADIENT, z));
        rec.section("color shift 8 colours zone 0");
        z.number_of_colors = 8;
        for i in 0..8u8 {
            z.colors[i as usize] = rgb(i * 16, 255 - i * 16, i);
        }
        rec.i2c(0x73, &p.set_zone(0, MODE_COLOR_SHIFT, z));
        rec.section("tricolor zone 1");
        z.number_of_colors = 3;
        rec.i2c(0x73, &p.set_zone(1, MODE_TRICOLOR, z));
        rec.section("save");
        rec.i2c(0x73, &[Protocol::save()]);
        assert_eq!(rec.blocks(), reference);
    }

    #[test]
    fn identify_reply_check() {
        assert!(Protocol::identify_ok(&[0xAB, 0x10, 0x52, 0x07]));
        assert!(!Protocol::identify_ok(&[0xAB, 0xAB, 0xAB, 0xAB]));
        assert!(!Protocol::identify_ok(&[0x00, 0x00, 0x00, 0x00]));
    }

    #[test]
    fn off_mode_sends_black_static() {
        let info = build_info("x".into(), "GPU", "mock".into(), None);
        let mut s = info.default_state();
        s.mode = info.mode_index("Off").unwrap();
        let (mode, cfgs) = zone_configs(&info, &s);
        assert_eq!(mode, MODE_STATIC);
        assert!(cfgs.iter().all(|c| c.colors[0] == Rgb::BLACK && c.brightness == 0));
    }

    #[test]
    fn brightness_and_speed_mapping() {
        let info = build_info("x".into(), "GPU", "mock".into(), None);
        let mut s = info.default_state();
        s.mode = info.mode_index("Flashing").unwrap();
        s.brightness = 100;
        s.speed = 100;
        let (_, c) = zone_configs(&info, &s);
        assert_eq!((c[0].brightness, c[0].speed), (0x63, 5));
        s.brightness = 0;
        s.speed = 0;
        let (_, c) = zone_configs(&info, &s);
        assert_eq!((c[0].brightness, c[0].speed), (0, 0));
    }
}
