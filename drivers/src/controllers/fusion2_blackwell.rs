// SPDX-License-Identifier: GPL-2.0-or-later
//! Gigabyte RGB Fusion 2 "Blackwell" GPU controller (I2C, 64-byte packets).
//! Used on RTX 50 series and, per OpenRGB, also on Radeon RX 9060/9070 cards.
//!
//! Ported from OpenRGB `Controllers/GigabyteRGBFusion2BlackwellGPUController`,
//! GPL-2.0-or-later. Thank you, OpenRGB contributors.

use crate::i2c::{readonly_dump, I2cDevice, I2cProbe};
use crate::{fit_colors, mode_of, DriverError, RgbController};
use std::time::{Duration, Instant};
use umbrella_core::{ColorMode, DeviceInfo, DeviceState, DeviceType, Led, Mode, Rgb, Zone, ZoneType};

/// Mode register: the card accepts at most ~9 updates per second here.
pub const REG_MODE: u8 = 0x12;
/// "Intelligent"/direct colour register: fast updates, used for Direct.
pub const REG_COLOR: u8 = 0x16;
pub const CMD_SAVE: u8 = 0x13;
pub const CMD_IDENTIFY: u8 = 0x10;

pub const MODE_DIRECT: u8 = 0x00;
pub const MODE_STATIC: u8 = 0x01;
pub const MODE_BREATHING: u8 = 0x02;
pub const MODE_FLASHING: u8 = 0x03;
pub const MODE_DUAL_FLASHING: u8 = 0x04;
pub const MODE_COLOR_CYCLE: u8 = 0x05;
pub const MODE_WAVE: u8 = 0x06;
pub const MODE_GRADIENT: u8 = 0x07;
pub const MODE_COLOR_SHIFT: u8 = 0x08;
pub const MODE_DAZZLE: u8 = 0x0A;
pub const MODE_CLAWS: u8 = 0x0C;
pub const MODE_OFF: u32 = 0x100;

pub const SPEED_MIN: u32 = 0x01;
pub const SPEED_MAX: u32 = 0x06;
pub const BRIGHTNESS_MIN: u32 = 0x01;
pub const BRIGHTNESS_MAX: u32 = 0x0A;
pub const NUM_ZONES: usize = 6;
pub const PACKET: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    Single,
    Gaming,
    Waterforce,
    AorusWaterforce,
    AorusMaster5080,
    AorusMaster5090DV2Ice,
}

impl Layout {
    pub fn parse(s: Option<&str>) -> Self {
        match s.unwrap_or("single") {
            "gaming" => Layout::Gaming,
            "waterforce" => Layout::Waterforce,
            "aorus_waterforce" => Layout::AorusWaterforce,
            "aorus_master_5080" => Layout::AorusMaster5080,
            "aorus_master_5090d_v2_ice" => Layout::AorusMaster5090DV2Ice,
            _ => Layout::Single,
        }
    }

    /// Hardware zones written per update (OpenRGB replicates GCC, which sends
    /// more packets than there are visible zones).
    pub fn hw_zones(self) -> u8 {
        match self {
            Layout::Single => 1,
            Layout::Gaming => 6,
            Layout::Waterforce => 3,
            Layout::AorusWaterforce => 5,
            Layout::AorusMaster5080 | Layout::AorusMaster5090DV2Ice => 6,
        }
    }

    fn color_offset(self) -> usize {
        match self {
            Layout::AorusMaster5080 | Layout::AorusMaster5090DV2Ice => 11,
            _ => 12,
        }
    }

    /// UI zones: (name, LED count).
    pub fn zones(self) -> Vec<(&'static str, usize)> {
        match self {
            Layout::Single => vec![("Side", 1)],
            Layout::Gaming => vec![("Right fan", 1), ("Left fan", 1), ("Centre fan", 1), ("Side", 1)],
            Layout::Waterforce => vec![("Waterblock", 1), ("Backplate", 1)],
            Layout::AorusWaterforce => vec![("Bottom logo", 1), ("Radiator fans", 1), ("Top logo", 1), ("Side logo", 1)],
            Layout::AorusMaster5080 => {
                vec![("Right fan", 8), ("Left fan", 8), ("Middle fan", 8), ("Side logo", 1), ("Top logo", 1)]
            }
            Layout::AorusMaster5090DV2Ice => {
                vec![("Right fan", 1), ("Left fan", 1), ("Middle fan", 1), ("Backplate", 1), ("Side logo", 1)]
            }
        }
    }

    /// Map a hardware zone to a UI zone; `None` means "skip this zone".
    fn ui_zone(self, hw: u8) -> Option<u8> {
        match self {
            Layout::AorusWaterforce => hw.checked_sub(1),
            Layout::AorusMaster5080 | Layout::AorusMaster5090DV2Ice if hw == 5 => Some(4),
            _ => Some(hw),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ZoneConfig {
    pub brightness: u8,
    pub colors: [Rgb; 8],
    pub number_of_colors: u8,
    pub speed: u8,
}

#[derive(Clone, Debug)]
pub struct Protocol {
    pub layout: Layout,
    zone_color: [Rgb; NUM_ZONES],
}

impl Protocol {
    pub fn new(layout: Layout) -> Self {
        Protocol { layout, zone_color: [Rgb::BLACK; NUM_ZONES] }
    }

    /// Port of `RGBFusion2BlackwellGPUController::SetMode`.
    fn set_mode(&mut self, ty: u8, zone: u8, mode: u8, cfg: &ZoneConfig) -> [u8; PACKET] {
        if cfg.number_of_colors == 0 && (zone as usize) < NUM_ZONES {
            self.zone_color[zone as usize] = cfg.colors[0];
        }
        let zc = self.zone_color.get(zone as usize).copied().unwrap_or_default();
        let mut p = [0u8; PACKET];
        p[..11].copy_from_slice(&[ty, 0x01, mode, cfg.speed, cfg.brightness, zc.r, zc.g, zc.b, 0, zone, cfg.number_of_colors]);
        let mut pos = self.layout.color_offset();
        for c in cfg.colors.iter().take(cfg.number_of_colors as usize) {
            if pos + 3 > PACKET {
                break;
            }
            p[pos..pos + 3].copy_from_slice(&[c.r, c.g, c.b]);
            pos += 3;
        }
        p
    }

    /// Port of `RGBFusion2BlackwellGPUController::SetZone`.
    pub fn set_zone(&mut self, zone: u8, mode: u8, mut cfg: ZoneConfig) -> [u8; PACKET] {
        if mode == MODE_BREATHING {
            cfg.brightness = BRIGHTNESS_MAX as u8;
        }
        let mode = if self.layout == Layout::AorusMaster5090DV2Ice && mode == MODE_DIRECT { MODE_STATIC } else { mode };
        let ty = if mode == MODE_DIRECT { REG_COLOR } else { REG_MODE };
        self.set_mode(ty, zone, mode, &cfg)
    }

    pub fn save() -> [u8; PACKET] {
        let mut p = [0u8; PACKET];
        p[0] = CMD_SAVE;
        p[1] = 0x01;
        p
    }

    pub fn identify() -> [u8; PACKET] {
        let mut p = [0u8; PACKET];
        p[0] = CMD_IDENTIFY;
        p[1] = 0x01;
        p
    }

    /// Replies seen by OpenRGB: 01 01 01 xx (RTX 50) and 01 02 01 00 (RX 9070 XT).
    pub fn identify_ok(r: &[u8; 4]) -> bool {
        r[0] == 0x01 && (r[1] == 0x01 || r[1] == 0x02) && r[2] == 0x01
    }

    /// Port of `RGBController_RGBFusion2BlackwellGPU::DeviceUpdateLEDs`.
    /// `zone_leds[i]` are the colours of UI zone i.
    pub fn update(&mut self, mode: u8, base: ZoneConfig, mode_colors: Option<&[Rgb]>, zone_leds: &[Vec<Rgb>]) -> Vec<[u8; PACKET]> {
        let mut cfg = base;
        cfg.number_of_colors = mode_colors.map(|c| c.len().min(8) as u8).unwrap_or(0);
        let last = zone_leds.last().and_then(|z| z.last()).copied().unwrap_or_default();
        let mut out = Vec::new();
        for hw in 0..self.layout.hw_zones() {
            let Some(ui) = self.layout.ui_zone(hw) else { continue };
            match zone_leds.get(ui as usize) {
                None => cfg.colors[0] = last,
                Some(leds) => {
                    for (i, c) in leds.iter().take(8).enumerate() {
                        cfg.colors[i] = *c;
                    }
                    // If the LEDs of a zone differ, all of them go in the packet.
                    // (Like OpenRGB, the count then carries over to later zones.)
                    if leds.iter().any(|c| *c != leds[0]) {
                        cfg.number_of_colors = leds.len().min(8) as u8;
                    }
                }
            }
            if let Some(mc) = mode_colors {
                for (i, c) in mc.iter().take(cfg.number_of_colors as usize).enumerate() {
                    cfg.colors[i] = *c;
                }
            }
            out.push(self.set_zone(hw, mode, cfg));
        }
        out
    }
}

pub fn modes(layout: Layout) -> Vec<Mode> {
    let b = |m: Mode| m.brightness(BRIGHTNESS_MIN, BRIGHTNESS_MAX).savable();
    let s = |m: Mode| m.speed(SPEED_MIN, SPEED_MAX);
    let mut v = vec![
        b(Mode::simple("Static", MODE_STATIC as u32).per_led()),
        b(Mode::simple("Direct", MODE_DIRECT as u32).per_led()).direct(),
        s(Mode::simple("Breathing", MODE_BREATHING as u32).per_led()).savable(),
        b(s(Mode::simple("Flashing", MODE_FLASHING as u32).per_led())),
        b(s(Mode::simple("Double flash", MODE_DUAL_FLASHING as u32).per_led())),
        b(s(Mode::simple("Colour cycle", MODE_COLOR_CYCLE as u32))),
    ];
    if layout != Layout::Single {
        v.push(b(s(Mode::simple("Wave", MODE_WAVE as u32))));
        v.push(b(s(Mode::simple("Gradient", MODE_GRADIENT as u32).per_led())));
        v.push(b(s(Mode::simple("Colour shift", MODE_COLOR_SHIFT as u32).mode_colors(1, 8))));
        if layout != Layout::AorusWaterforce {
            v.push(b(s(Mode::simple("Dazzle", MODE_DAZZLE as u32).mode_colors(1, 8))));
        }
    }
    if layout == Layout::AorusMaster5080 {
        v.push(b(s(Mode::simple("Claws", MODE_CLAWS as u32).per_led())));
    }
    v.push(Mode::simple("Off", MODE_OFF));
    v
}

pub fn build_info(id: String, name: &str, location: String, match_key: Option<String>, layout: Layout) -> DeviceInfo {
    let zl = layout.zones();
    let n = zl.len() as f32;
    let zones = zl
        .iter()
        .enumerate()
        .map(|(i, (name, leds))| {
            let cx = (i as f32 + 0.5) / n;
            if *leds > 1 {
                Zone::ring(name, *leds, cx, 0.5, 0.12)
            } else {
                Zone { name: name.to_string(), kind: ZoneType::Single, leds: vec![Led { name: name.to_string(), x: cx, y: 0.5 }] }
            }
        })
        .collect();
    DeviceInfo {
        id,
        name: name.to_string(),
        vendor: "Gigabyte".into(),
        kind: DeviceType::Gpu,
        location,
        driver: "Gigabyte RGB Fusion 2 GPU (Blackwell-style)".into(),
        match_key,
        zones,
        modes: modes(layout),
        physical_x: 0.5,
        physical_y: 0.55,
        // 0x12 accepts ~9 writes/s; Direct (0x16) is faster. Gaming-layout effect
        // frames use 0x12 (see held_mode), so they are spaced for it.
        min_write_interval_ms: if layout == Layout::Gaming { 112 } else { 40 },
    }
}

/// OpenRGB: Gaming-layout cards "dont maintain the colors" in Direct (0x16), so on an
/// RX 9070 GRE every effect frame blinks back off. Static (0x12) holds them.
fn held_mode(layout: Layout, mode: u8) -> u8 {
    if layout == Layout::Gaming && mode == MODE_DIRECT {
        MODE_STATIC
    } else {
        mode
    }
}

/// Leaves out effect packets nobody would see, on cards that hold their colours. The amdgpu bus
/// keeps a CPU core busy for about 9 ms per packet, so every packet counts.
#[derive(Default)]
struct FrameGate {
    /// What each zone shows and when it was sent.
    sent: Vec<([u8; PACKET], Instant)>,
}

impl FrameGate {
    /// Smallest colour step (per channel, of 255) worth sending at once.
    const STEP: u8 = 5;
    /// A smaller difference goes out after this long, so a fade always ends on its exact colour.
    const SETTLE: Duration = Duration::from_millis(400);
    /// Send unchanged zones again this often, in case the card reset itself.
    const REFRESH: Duration = Duration::from_secs(10);

    fn due(&mut self, pkts: &[[u8; PACKET]], now: Instant) -> Vec<[u8; PACKET]> {
        if self.sent.len() != pkts.len() {
            self.sent = pkts.iter().map(|p| (*p, now)).collect();
            return pkts.to_vec();
        }
        let mut out = Vec::new();
        for (p, (old, at)) in pkts.iter().zip(&mut self.sent) {
            let step = p.iter().zip(old.iter()).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0);
            let age = now.duration_since(*at);
            if step >= Self::STEP || (step > 0 && age >= Self::SETTLE) || age >= Self::REFRESH {
                (*old, *at) = (*p, now);
                out.push(*p);
            }
        }
        out
    }
}

pub struct Fusion2Blackwell {
    info: DeviceInfo,
    dev: I2cDevice,
    probe: I2cProbe,
    proto: Protocol,
    identify_reply: [u8; 4],
    gate: FrameGate,
}

impl Fusion2Blackwell {
    pub fn open(info: DeviceInfo, layout: Layout, dev: I2cDevice, probe: I2cProbe) -> Result<Option<Self>, DriverError> {
        dev.write(&Protocol::identify())?;
        let mut reply = [0u8; 4];
        dev.read(&mut reply)?;
        if !Protocol::identify_ok(&reply) {
            log::info!("{}: 0x{:02X} identify reply {:02X?} is not a Fusion 2 Blackwell controller", dev.bus_name(), dev.addr(), reply);
            return Ok(None);
        }
        Ok(Some(Fusion2Blackwell { info, dev, probe, proto: Protocol::new(layout), identify_reply: reply, gate: FrameGate::default() }))
    }

    fn zone_leds(&self, colors: &[Rgb]) -> Vec<Vec<Rgb>> {
        let colors = fit_colors(colors, self.info.led_count());
        (0..self.info.zones.len()).map(|z| colors[self.info.zone_range(z)].to_vec()).collect()
    }

    fn send(&self, pkts: &[[u8; PACKET]]) -> Result<(), DriverError> {
        for p in pkts {
            self.dev.write(p)?;
        }
        Ok(())
    }
}

impl RgbController for Fusion2Blackwell {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn apply(&mut self, s: &DeviceState) -> Result<(), DriverError> {
        self.gate = FrameGate::default();
        let m = mode_of(&self.info, s).clone();
        let off = m.value == MODE_OFF;
        let mode = if off { MODE_STATIC } else { held_mode(self.proto.layout, m.value as u8) };
        let base = ZoneConfig {
            brightness: if off {
                BRIGHTNESS_MIN as u8
            } else if m.has_brightness {
                m.brightness_from_percent(s.brightness) as u8
            } else {
                BRIGHTNESS_MAX as u8
            },
            speed: if m.has_speed { m.speed_from_percent(s.speed) as u8 } else { 3 },
            ..Default::default()
        };
        let leds = if off { self.zone_leds(&[Rgb::BLACK]) } else { self.zone_leds(&s.colors) };
        let mc = (m.color_mode == ColorMode::ModeSpecific).then_some(&s.mode_colors[..]);
        let pkts = self.proto.update(mode, base, mc, &leds);
        self.send(&pkts)
    }

    fn set_leds(&mut self, colors: &[Rgb]) -> Result<(), DriverError> {
        let base = ZoneConfig { brightness: BRIGHTNESS_MAX as u8, speed: 3, ..Default::default() };
        let leds = self.zone_leds(colors);
        let mut pkts = self.proto.update(held_mode(self.proto.layout, MODE_DIRECT), base, None, &leds);
        // Only cards driven in Static keep a zone that isn't sent again.
        if self.proto.layout == Layout::Gaming {
            pkts = self.gate.due(&pkts, Instant::now());
        }
        let sent = self.send(&pkts);
        if sent.is_err() {
            self.gate = FrameGate::default();
        }
        sent
    }

    fn save_to_device(&mut self) -> Result<(), DriverError> {
        self.dev.write(&Protocol::save())
    }

    fn supports_save(&self) -> bool {
        true
    }

    fn debug_info(&mut self) -> Option<String> {
        Some(format!(
            "Gigabyte RGB Fusion 2 GPU, Blackwell-style 64-byte protocol ({:?} layout)\nIdentified by: {}\nIdentify reply: {:02X?}\n\n{}",
            self.proto.layout,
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

    #[test]
    fn matches_openrgb_reference() {
        let reference = reference_blocks(include_str!("../../tests/reference/fusion2_blackwell.txt"));
        let mut p = Protocol::new(Layout::Gaming);
        let mut rec = Recorder::default();
        let rgb = Rgb::new;
        let mut z = ZoneConfig { speed: 3, brightness: 10, ..Default::default() };
        let cols = [rgb(0xFF, 0, 0), rgb(0, 0xFF, 0), rgb(0, 0, 0xFF), rgb(0x11, 0x22, 0x33)];
        rec.section("static gaming layout: 6 hw zones, zones 4,5 reuse last colour");
        for i in 0..6usize {
            z.colors[0] = cols[i.min(3)];
            rec.i2c(0x75, &[p.set_zone(i as u8, MODE_STATIC, z)]);
        }
        rec.section("direct zone 0");
        z.colors[0] = rgb(1, 2, 3);
        rec.i2c(0x75, &[p.set_zone(0, MODE_DIRECT, z)]);
        rec.section("breathing zone 1 brightness forced");
        z.brightness = 1;
        z.speed = 6;
        z.colors[0] = rgb(0xAA, 0xBB, 0xCC);
        rec.i2c(0x75, &[p.set_zone(1, MODE_BREATHING, z)]);
        rec.section("color shift 3 colours zone 2");
        z.brightness = 5;
        z.speed = 1;
        z.number_of_colors = 3;
        z.colors[0] = rgb(1, 1, 1);
        z.colors[1] = rgb(2, 2, 2);
        z.colors[2] = rgb(3, 3, 3);
        rec.i2c(0x75, &[p.set_zone(2, MODE_COLOR_SHIFT, z)]);
        rec.section("save");
        rec.i2c(0x75, &[Protocol::save()]);
        assert_eq!(rec.blocks(), reference);
    }

    #[test]
    fn update_gaming_layout_writes_six_zones() {
        let mut p = Protocol::new(Layout::Gaming);
        let leds = vec![vec![Rgb::RED], vec![Rgb::GREEN], vec![Rgb::BLUE], vec![Rgb::WHITE]];
        let base = ZoneConfig { brightness: 10, speed: 3, ..Default::default() };
        let pk = p.update(MODE_STATIC, base, None, &leds);
        assert_eq!(pk.len(), 6);
        assert_eq!(&pk[0][5..8], &[0xFF, 0, 0]);
        assert_eq!(&pk[3][5..8], &[0xFF, 0xFF, 0xFF]);
        assert_eq!(&pk[5][5..8], &[0xFF, 0xFF, 0xFF]); // hw zone 5 → last colour
        assert!(pk.iter().all(|x| x[0] == REG_MODE && x[10] == 0));
    }

    #[test]
    fn aorus_waterforce_skips_zone_zero() {
        let mut p = Protocol::new(Layout::AorusWaterforce);
        let leds = vec![vec![Rgb::RED]; 4];
        let pk = p.update(MODE_STATIC, ZoneConfig::default(), None, &leds);
        assert_eq!(pk.len(), 4);
        assert_eq!(pk[0][9], 1);
    }

    #[test]
    fn identify_check() {
        assert!(Protocol::identify_ok(&[1, 2, 1, 0]));
        assert!(Protocol::identify_ok(&[1, 1, 1, 0x10]));
        assert!(!Protocol::identify_ok(&[0xAB, 0x10, 0x52, 0x07]));
    }

    #[test]
    fn gaming_layout_holds_effect_frames_in_static() {
        assert_eq!(held_mode(Layout::Gaming, MODE_DIRECT), MODE_STATIC);
        assert_eq!(held_mode(Layout::Gaming, MODE_BREATHING), MODE_BREATHING);
        assert_eq!(held_mode(Layout::Single, MODE_DIRECT), MODE_DIRECT);
        assert_eq!(build_info("g".into(), "g", String::new(), None, Layout::Gaming).min_write_interval_ms, 112);
    }

    #[test]
    fn frame_gate_leaves_out_only_steps_too_small_to_see() {
        let (a, near, far, t) = ([10u8; PACKET], [12u8; PACKET], [40u8; PACKET], Instant::now());
        let at = |ms| t + Duration::from_millis(ms);
        let mut g = FrameGate::default();
        assert_eq!(g.due(&[a, a], at(0)), vec![a, a]);
        assert_eq!(g.due(&[near, far], at(112)), vec![far], "a visible step is never held back");
        assert_eq!(g.due(&[near, far], at(450)), vec![near], "the exact colour follows");
        assert!(g.due(&[near, far], at(900)).is_empty(), "nothing changed");
        assert_eq!(g.due(&[near, far], at(10_500)), vec![near, far], "full refresh");
    }

    #[test]
    fn direct_mode_uses_fast_register() {
        let mut p = Protocol::new(Layout::Gaming);
        let leds = vec![vec![Rgb::RED]; 4];
        let pk = p.update(MODE_DIRECT, ZoneConfig::default(), None, &leds);
        assert!(pk.iter().all(|x| x[0] == REG_COLOR));
    }
}
