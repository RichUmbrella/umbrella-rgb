// SPDX-License-Identifier: GPL-2.0-or-later
//! ASUS Aura USB controllers (motherboard and addressable header controllers).
//!
//! Ported from OpenRGB `Controllers/AsusAuraUSBController` (AsusAuraUSBController,
//! AsusAuraMainboardController, AsusAuraAddressableController), GPL-2.0-or-later.

use crate::hid::HidDevice;
use crate::{fit_colors, mode_of, DriverError, RgbController};
use std::time::Duration;
use umbrella_core::{ColorMode, DeviceInfo, DeviceState, DeviceType, Mode, Rgb, Zone};

pub const REQUEST_FIRMWARE: u8 = 0x82;
pub const REQUEST_CONFIG: u8 = 0xB0;
pub const CONTROL_DIRECT: u8 = 0x40;
pub const DIRECT_APPLY: u8 = 0x80;
pub const DIRECT_OVERFLOW: u8 = 0x10;
pub const MB_EFFECT: u8 = 0x35;
pub const MB_EFFECT_COLOR: u8 = 0x36;
pub const MB_COMMIT: u8 = 0x3F;
pub const ADDR_EFFECT: u8 = 0x3B;
pub const LEDS_PER_PACKET: usize = 20;
pub const MODE_DIRECT: u8 = 0xFF;
/// LEDs assumed on an addressable header (the controller cannot report it).
pub const DEFAULT_ARGB_LEDS: usize = 30;

pub type Packet = [u8; 65];

fn pkt(head: &[u8]) -> Packet {
    let mut p = [0u8; 65];
    p[0] = 0xEC;
    p[1..=head.len()].copy_from_slice(head);
    p
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelKind {
    Fixed,
    Addressable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Channel {
    pub effect_channel: u8,
    pub direct_channel: u8,
    /// LED count OpenRGB uses for effect colour masks (1 for ARGB headers).
    pub num_leds: u8,
    pub kind: ChannelKind,
}

pub fn firmware_request() -> Packet {
    pkt(&[REQUEST_FIRMWARE])
}
pub fn config_request() -> Packet {
    pkt(&[REQUEST_CONFIG])
}
pub fn gen1() -> Packet {
    pkt(&[0x52, 0x53, 0x00, 0x01])
}
pub fn commit() -> Packet {
    pkt(&[MB_COMMIT, 0x55])
}

/// Channel list from the 60-byte config table (mainboard controllers).
pub fn mainboard_channels(table: &[u8; 60], firmware: &str) -> Vec<Channel> {
    let total = table[0x1B];
    let argb = table[0x02];
    let mut out = Vec::new();
    let mut effect_channel = 0u8;
    if total > 0 {
        let from_zero = firmware.starts_with("AULA3-AR32");
        out.push(Channel {
            effect_channel: if from_zero { argb } else { 0 },
            direct_channel: 0x04,
            num_leds: total,
            kind: ChannelKind::Fixed,
        });
        if !from_zero {
            effect_channel += 1;
        }
    }
    for i in 0..argb {
        out.push(Channel { effect_channel, direct_channel: i, num_leds: 1, kind: ChannelKind::Addressable });
        effect_channel += 1;
    }
    out
}

pub fn addressable_channels(table: &[u8; 60]) -> Vec<Channel> {
    (0..table[0x02]).map(|i| Channel { effect_channel: 0x01, direct_channel: i, num_leds: 1, kind: ChannelKind::Addressable }).collect()
}

/// Port of `AuraUSBController::SendDirect`.
pub fn direct_packets(device: u8, colors: &[Rgb]) -> Vec<Packet> {
    let total = colors.len();
    let mut out = Vec::new();
    let mut command = device;
    let mut offset: u8 = 0;
    let mut in_packet = LEDS_PER_PACKET;
    let mut configured = 0usize;
    while configured < total {
        if configured + in_packet < total {
            configured += in_packet;
        } else {
            command |= DIRECT_APPLY;
            in_packet = total - configured;
            configured = total;
        }
        let mut p = pkt(&[CONTROL_DIRECT, command, offset, in_packet as u8]);
        for i in 0..in_packet {
            let c = colors[configured - in_packet + i];
            p[5 + i * 3..8 + i * 3].copy_from_slice(&[c.r, c.g, c.b]);
        }
        out.push(p);
        offset = offset.wrapping_add(in_packet as u8);
        if configured > 255 {
            command |= DIRECT_OVERFLOW;
            offset = (configured - 256) as u8;
        }
    }
    out
}

/// Port of `AuraMainboardController::SetMode` (effect + colour packets).
pub fn mainboard_mode(channels: &[Channel], ch: usize, mode: u8, c: Rgb, shutdown: bool) -> Vec<Packet> {
    let info = channels[ch];
    let mut out = vec![pkt(&[MB_EFFECT, info.effect_channel, 0, shutdown as u8, mode])];
    if mode == MODE_DIRECT {
        return out;
    }
    let start: u32 = channels[..ch].iter().map(|x| x.num_leds as u32).sum();
    let n = info.num_leds as u32;
    let mask: u16 = (((1u32 << n) - 1) << start) as u16;
    let mut p = pkt(&[MB_EFFECT_COLOR, (mask >> 8) as u8, mask as u8, shutdown as u8]);
    for i in 0..n {
        let o = 5 + 3 * (start + i) as usize;
        if o + 3 <= p.len() {
            p[o..o + 3].copy_from_slice(&[c.r, c.g, c.b]);
        }
    }
    out.push(p);
    out
}

/// Port of `AuraAddressableController::SendEffect`.
pub fn addressable_mode(ch: &Channel, mode: u8, c: Rgb) -> Packet {
    pkt(&[ADDR_EFFECT, ch.direct_channel, 0, mode, c.r, c.g, c.b])
}

pub fn modes() -> Vec<Mode> {
    let s = |m: Mode| m.speed(0, 0); // Aura USB effects have no speed byte here.
    vec![
        Mode::simple("Direct", MODE_DIRECT as u32).per_led().direct(),
        Mode::simple("Off", 0),
        Mode::simple("Static", 1).mode_colors(1, 1).savable(),
        Mode::simple("Breathing", 2).mode_colors(1, 1).savable(),
        Mode::simple("Flashing", 3).mode_colors(1, 1).savable(),
        s(Mode::simple("Spectrum cycle", 4)).savable(),
        Mode::simple("Rainbow", 5).savable(),
        Mode::simple("Spectrum breathing", 6).savable(),
        Mode::simple("Chase fade", 7).mode_colors(1, 1).savable(),
        Mode::simple("Chase", 9).mode_colors(1, 1).savable(),
        Mode::simple("Random flicker", 13).savable(),
    ]
}

pub struct AuraUsb {
    info: DeviceInfo,
    dev: Box<dyn HidDevice>,
    channels: Vec<Channel>,
    mainboard: bool,
    in_direct: bool,
    firmware: String,
}

impl AuraUsb {
    pub fn open(mut dev: Box<dyn HidDevice>, id: String, name: &str, mainboard: bool, match_key: String) -> Result<Self, DriverError> {
        let mut buf = [0u8; 65];
        dev.write(&firmware_request())?;
        let n = dev.read_timeout(&mut buf, Duration::from_millis(500))?;
        let firmware =
            if n > 2 && buf[1] == 0x02 { String::from_utf8_lossy(&buf[2..18]).trim_end_matches('\0').to_string() } else { String::new() };
        dev.write(&config_request())?;
        let n = dev.read_timeout(&mut buf, Duration::from_millis(500))?;
        if n < 64 || buf[1] != 0x30 {
            return Err(DriverError::Protocol("no configuration table from Aura controller".into()));
        }
        let mut table = [0u8; 60];
        table.copy_from_slice(&buf[4..64]);
        let channels = if mainboard {
            dev.write(&gen1())?;
            mainboard_channels(&table, &firmware)
        } else {
            addressable_channels(&table)
        };
        let zones = channels
            .iter()
            .enumerate()
            .map(|(i, c)| match c.kind {
                ChannelKind::Fixed => Zone::linear("Motherboard", c.num_leds as usize, 0.3),
                ChannelKind::Addressable => Zone::linear(&format!("ARGB header {}", i), DEFAULT_ARGB_LEDS, 0.5 + 0.1 * i as f32),
            })
            .collect();
        let info = DeviceInfo {
            id,
            name: name.to_string(),
            vendor: "ASUS".into(),
            kind: DeviceType::Motherboard,
            location: format!("HID {}", dev.path().display()),
            driver: "ASUS Aura USB".into(),
            match_key: Some(match_key),
            zones,
            modes: modes(),
            physical_x: 0.4,
            physical_y: 0.35,
            min_write_interval_ms: 16,
        };
        Ok(AuraUsb { info, dev, channels, mainboard, in_direct: false, firmware })
    }

    fn write_all(&mut self, pkts: &[Packet]) -> Result<(), DriverError> {
        for p in pkts {
            self.dev.write(p)?;
        }
        Ok(())
    }

    fn set_mode(&mut self, mode: u8, c: Rgb, shutdown: bool) -> Result<(), DriverError> {
        for i in 0..self.channels.len() {
            let pkts = if self.mainboard {
                if shutdown && self.channels[i].kind != ChannelKind::Fixed {
                    continue;
                }
                mainboard_mode(&self.channels, i, mode, c, shutdown)
            } else {
                vec![addressable_mode(&self.channels[i], mode, c)]
            };
            self.write_all(&pkts)?;
        }
        Ok(())
    }
}

impl RgbController for AuraUsb {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn apply(&mut self, s: &DeviceState) -> Result<(), DriverError> {
        let m = mode_of(&self.info, s).clone();
        if m.value as u8 == MODE_DIRECT {
            self.in_direct = false;
            return self.set_leds(&s.colors);
        }
        self.in_direct = false;
        let c = if m.color_mode == ColorMode::ModeSpecific { s.mode_colors.first().copied().unwrap_or(Rgb::WHITE) } else { Rgb::BLACK };
        self.set_mode(m.value as u8, c, false)?;
        if self.mainboard {
            self.dev.write(&commit())?;
        }
        Ok(())
    }

    fn set_leds(&mut self, colors: &[Rgb]) -> Result<(), DriverError> {
        if !self.in_direct {
            self.set_mode(MODE_DIRECT, Rgb::BLACK, false)?;
            self.in_direct = true;
        }
        let colors = fit_colors(colors, self.info.led_count());
        for (zi, ch) in self.channels.clone().iter().enumerate() {
            let r = self.info.zone_range(zi);
            let pkts = direct_packets(ch.direct_channel, &colors[r]);
            self.write_all(&pkts)?;
        }
        Ok(())
    }

    fn save_to_device(&mut self) -> Result<(), DriverError> {
        if !self.mainboard {
            return Err(DriverError::Unsupported);
        }
        self.dev.write(&commit())?;
        Ok(())
    }

    fn supports_save(&self) -> bool {
        self.mainboard
    }

    fn debug_info(&mut self) -> Option<String> {
        Some(format!("ASUS Aura USB, firmware '{}', channels {:?}", self.firmware, self.channels))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controllers::testutil::{reference_blocks, Recorder};

    #[test]
    fn matches_openrgb_reference() {
        let reference = reference_blocks(include_str!("../../tests/reference/aura_usb.txt"));
        let mut table = [0u8; 60];
        table[0x02] = 1;
        table[0x1B] = 5;
        table[0x1D] = 1;
        let ch = mainboard_channels(&table, "");
        let mut rec = Recorder::default();
        let w = |rec: &mut Recorder, p: &[Packet]| rec.hid_writes(&p.iter().map(|x| x.to_vec()).collect::<Vec<_>>());
        rec.section("constructor (firmware, config table, gen1)");
        w(&mut rec, &[firmware_request(), config_request(), gen1()]);
        rec.section("static red on mainboard channel 0");
        w(&mut rec, &mainboard_mode(&ch, 0, 1, Rgb::RED, false));
        rec.section("breathing green on addressable channel 1");
        w(&mut rec, &mainboard_mode(&ch, 1, 2, Rgb::GREEN, false));
        rec.section("direct mode + 25 LEDs on channel 1 (addressable, direct channel 0)");
        w(&mut rec, &mainboard_mode(&ch, 1, MODE_DIRECT, Rgb::BLACK, false));
        let cols: Vec<Rgb> = (0..25u8).map(|i| Rgb::new(i, 2 * i, 255 - i)).collect();
        w(&mut rec, &direct_packets(ch[1].direct_channel, &cols));
        rec.section("mainboard direct 5 LEDs (direct channel 4)");
        w(&mut rec, &direct_packets(ch[0].direct_channel, &cols[..5]));
        rec.section("commit");
        w(&mut rec, &[commit()]);
        assert_eq!(rec.blocks(), reference);
    }

    #[test]
    fn direct_overflow_past_255_leds() {
        let cols = vec![Rgb::WHITE; 300];
        let p = direct_packets(0, &cols);
        assert_eq!(p.len(), 15);
        assert_eq!(p[13][2] & DIRECT_OVERFLOW, DIRECT_OVERFLOW);
        assert_eq!(p[14][2] & DIRECT_APPLY, DIRECT_APPLY);
    }
}
