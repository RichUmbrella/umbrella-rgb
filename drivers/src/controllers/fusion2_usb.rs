// SPDX-License-Identifier: GPL-2.0-or-later
//! Gigabyte RGB Fusion 2 motherboard controller (ITE IT8297/IT5702/IT5711, USB HID).
//!
//! Ported from OpenRGB `Controllers/GigabyteRGBFusion2USBController`,
//! GPL-2.0-or-later. Board-specific zone layouts (and ARGB header direct
//! mode) are not ported yet; the eight effect slots are exposed as zones.

use crate::hid::HidDevice;
use crate::{fit_colors, mode_of, DriverError, RgbController};
use parking_lot::Mutex;
use std::sync::Arc;
use umbrella_core::config::SlotRole;
use umbrella_core::{DeviceInfo, DeviceState, DeviceType, Mode, Rgb, Zone};

pub const REPORT_ID: u8 = 0xCC;
pub const EFFECT_NONE: u8 = 0;
pub const EFFECT_STATIC: u8 = 1;
pub const EFFECT_PULSE: u8 = 2;
pub const EFFECT_BLINKING: u8 = 3;
pub const EFFECT_COLORCYCLE: u8 = 4;
pub const EFFECT_WAVE: u8 = 6;
pub const EFFECT_RANDOM: u8 = 8;
pub const EFFECT_DFLASH: u8 = 15;
pub const SLOTS: usize = 8;

pub type Packet = [u8; 64];

pub fn cc(a: u8, b: u8, c: u8) -> Packet {
    let mut p = [0u8; 64];
    p[..4].copy_from_slice(&[REPORT_ID, a, b, c]);
    p
}

/// Port of `PktEffect::Init` + `RGBFusion2USBController::SetLEDEffect`.
/// `led = None` means all LEDs. Returns the packet and the zone bit(s).
pub fn effect_packet(led: Option<u8>, mode: u8, speed: u16, brightness: u8, random: bool, color: Rgb, pid: u16) -> (Packet, u32) {
    let (zone0, header): (u32, u8) = match led {
        None => (if pid == 0x5711 { 0x07FF } else { 0xFF }, 0x20),
        Some(l) if l < 8 => (1 << l, 0x20 + l),
        Some(l) if l < 11 => (1 << l, 0x90 + (l - 8)),
        Some(_) => (0, 0),
    };
    let mut effect_type = mode;
    let mut param = [if random { 7u8 } else { 0 }, 0, 0, 0];
    let mut period = [0u16; 4];
    match mode {
        EFFECT_PULSE => {
            period[0] = if speed <= 6 { 400 + speed * 100 } else { 1000 + (speed - 6) * 200 };
            period[1] = period[0];
            period[2] = 200;
        }
        EFFECT_DFLASH | EFFECT_BLINKING => {
            if mode == EFFECT_DFLASH {
                effect_type = 3;
                param[1] = 1;
                param[2] = 2;
            }
            period[0] = 100;
            period[1] = 100;
            period[2] = speed * 200 + 700;
        }
        EFFECT_COLORCYCLE => {
            period[0] = (speed * 100 + 300) + if speed > 8 { 1300 * (speed - 8) } else { 0 };
            period[1] = period[0].wrapping_sub(200);
            param[0] = 7;
        }
        EFFECT_WAVE => {
            let s = speed + 1;
            period[0] = ((s * s + s + 10) * 5) / 2;
            param[0] = 7;
            param[1] = 1;
        }
        EFFECT_RANDOM => {
            period[0] = 100;
            param[0] = 1;
            param[1] = 5;
        }
        _ => {}
    }
    let mut p = [0u8; 64];
    p[0] = REPORT_ID;
    p[1] = header;
    p[2..6].copy_from_slice(&zone0.to_le_bytes());
    // zone1 [6..10] and reserved [10] stay 0
    p[11] = effect_type;
    p[12] = brightness;
    p[13] = 0; // min brightness
               // color0 is RGBToBGRColor(RGBColor) stored little-endian: bytes B, G, R, 0
    p[14..18].copy_from_slice(&[color.b, color.g, color.r, 0]);
    for (i, v) in period.iter().enumerate() {
        p[22 + i * 2..24 + i * 2].copy_from_slice(&v.to_le_bytes());
    }
    p[30..34].copy_from_slice(&param);
    (p, zone0)
}

/// Init sequence OpenRGB sends: query hardware info, clear the effect slots,
/// apply, disable beat (audio sync) mode.
pub fn init_packets() -> Vec<Packet> {
    let mut v = vec![cc(0x60, 0, 0)];
    for i in 0..SLOTS as u8 {
        v.push(cc(0x20 + i, 0, 0));
    }
    v.push(cc(0x28, 0xFF, 0));
    v.push(cc(0x31, 0, 0));
    v
}

pub fn apply_packet(mask: u32) -> Packet {
    let mut p = [0u8; 64];
    p[0] = REPORT_ID;
    p[1] = 0x28;
    p[2..6].copy_from_slice(&mask.to_le_bytes());
    p
}

pub fn modes() -> Vec<Mode> {
    let b = |m: Mode| m.brightness(0, 255).savable();
    let s = |m: Mode| m.speed(0, 9);
    vec![
        b(Mode::simple("Static", EFFECT_STATIC as u32).per_led()).direct(),
        b(s(Mode::simple("Breathing", EFFECT_PULSE as u32).per_led())),
        b(s(Mode::simple("Flashing", EFFECT_BLINKING as u32).per_led())),
        b(s(Mode::simple("Double flash", EFFECT_DFLASH as u32).per_led())),
        b(s(Mode::simple("Colour cycle", EFFECT_COLORCYCLE as u32))),
        b(s(Mode::simple("Wave", EFFECT_WAVE as u32))),
        b(Mode::simple("Random", EFFECT_RANDOM as u32)),
        Mode::simple("Off", EFFECT_NONE as u32),
    ]
}

/// The physical controller. Board and fan views share it; each slot keeps
/// its own effect settings so views can run different modes.
struct Hub {
    dev: Box<dyn HidDevice>,
    pid: u16,
    slots: [(u8, u16, u8, Rgb); SLOTS],
    /// Slots written since the last apply, and when that apply went out. The
    /// controller drops an apply that follows the previous one too closely, so
    /// views sharing it merge theirs (as OpenRGB does: all zones, then one apply).
    pending: u32,
    last_apply: Option<std::time::Instant>,
}

/// Minimum gap between applies (the controller's write interval before views shared it).
const APPLY_GAP: std::time::Duration = std::time::Duration::from_millis(20);

impl Hub {
    fn since_apply(&self) -> std::time::Duration {
        self.last_apply.map_or(APPLY_GAP, |t| t.elapsed())
    }

    fn send_apply(&mut self) -> Result<(), DriverError> {
        self.last_apply = Some(std::time::Instant::now());
        // Cleared only once it is out, so a failed send is tried again on the next flush.
        self.dev.send_feature(&apply_packet(self.pending))?;
        self.pending = 0;
        Ok(())
    }

    /// One effect packet per slot, then one apply. Inside the gap the apply is
    /// left pending for `flush` (next effects tick) instead of sleeping, so
    /// several views changing together cost one apply and no waiting.
    fn write(&mut self, which: &[usize]) -> Result<(), DriverError> {
        for &i in which {
            let (mode, speed, brightness, color) = self.slots[i];
            let (p, z) = effect_packet(Some(i as u8), mode, speed, brightness, false, color, self.pid);
            self.dev.send_feature(&p)?;
            self.pending |= z;
        }
        self.flush()
    }

    fn flush(&mut self) -> Result<(), DriverError> {
        if self.pending != 0 && self.since_apply() >= APPLY_GAP {
            self.send_apply()?;
        }
        Ok(())
    }

    /// Software-effect frame. Applies at most once per gap; anything left
    /// pending goes out with the next frame.
    fn direct(&mut self, which: &[usize], colors: &[Rgb]) -> Result<(), DriverError> {
        for (&i, c) in which.iter().zip(colors) {
            let (p, z) = effect_packet(Some(i as u8), EFFECT_STATIC, 0, 255, false, *c, self.pid);
            self.dev.send_feature(&p)?;
            self.pending |= z;
        }
        if self.since_apply() < APPLY_GAP {
            return Ok(());
        }
        // Fast apply, as OpenRGB does for direct updates.
        self.pending = 0;
        self.last_apply = Some(std::time::Instant::now());
        let b = if self.pid == 0x5711 { 0x07 } else { 0x00 };
        self.dev.send_feature(&cc(0x28, 0xFF, b)).map(|_| ())
    }
}

impl Drop for Hub {
    // Nothing deferred may be lost when the app (or a CLI command) ends.
    fn drop(&mut self) {
        if self.pending != 0 {
            if let Some(wait) = APPLY_GAP.checked_sub(self.since_apply()) {
                std::thread::sleep(wait);
            }
            let _ = self.send_apply();
        }
    }
}

/// One device card's share of the controller: the board, or a slot marked as fans.
pub struct Fusion2Usb {
    info: DeviceInfo,
    hub: Arc<Mutex<Hub>>,
    slots: Vec<usize>,
    key: String,
}

fn slot_zones(slots: &[usize]) -> Vec<Zone> {
    slots.iter().map(|&i| Zone::single_at(&format!("LED {}", i + 1), (i as f32 + 0.5) / SLOTS as f32, 0.3)).collect()
}

impl Fusion2Usb {
    pub fn open(mut dev: Box<dyn HidDevice>, id: String, name: &str, pid: u16, match_key: String) -> Result<Self, DriverError> {
        let init = init_packets();
        dev.send_feature(&init[0])?;
        let mut info_buf = [0u8; 64];
        info_buf[0] = REPORT_ID;
        let _ = dev.get_feature(&mut info_buf);
        for p in &init[1..] {
            dev.send_feature(p)?;
        }
        // Let the ARGB headers run hardware effects: clear every "builtin effect
        // disabled" bit (OpenRGB SetStripBuiltinEffectState(hdr, true) for each
        // header). Firmware sets these at power-on, and effect writes are ignored
        // while they are set. OpenRGB sleeps 50 ms after this report.
        dev.send_feature(&cc(0x32, 0, 0))?;
        std::thread::sleep(std::time::Duration::from_millis(50));
        let slots: Vec<usize> = (0..SLOTS).collect();
        let info = DeviceInfo {
            id,
            name: name.to_string(),
            vendor: "Gigabyte".into(),
            kind: DeviceType::Motherboard,
            location: format!("HID {}", dev.path().display()),
            driver: "Gigabyte RGB Fusion 2 USB".into(),
            match_key: Some(match_key.clone()),
            zones: slot_zones(&slots),
            modes: modes(),
            physical_x: 0.4,
            physical_y: 0.35,
            // Pacing is done by the shared Hub (APPLY_GAP), not per view.
            min_write_interval_ms: 0,
        };
        // The init sequence ended with an apply; the next one must respect the gap.
        let hub =
            Hub { dev, pid, slots: [(EFFECT_STATIC, 0, 255, Rgb::BLACK); SLOTS], pending: 0, last_apply: Some(std::time::Instant::now()) };
        Ok(Fusion2Usb { info, hub: Arc::new(Mutex::new(hub)), slots, key: match_key })
    }

    /// Split off the slots the user marked: each fan slot becomes its own Fan
    /// device, deleted slots are switched off and left out. The board keeps the rest.
    pub fn split(self, roles: &[SlotRole]) -> Result<Vec<Fusion2Usb>, DriverError> {
        let mine: Vec<&SlotRole> = roles.iter().filter(|r| r.device == self.key && r.slot < SLOTS).collect();
        let hidden: Vec<usize> = mine.iter().filter(|r| r.hidden).map(|r| r.slot).collect();
        if !hidden.is_empty() {
            self.hub.lock().write(&hidden)?;
        }
        let mut out = Vec::new();
        for r in mine.iter().filter(|r| !r.hidden) {
            let mut info = self.info.clone();
            info.id = format!("{}:slot{}", self.info.id, r.slot + 1);
            info.match_key = Some(format!("{}:slot{}", self.key, r.slot + 1));
            info.name = if r.name.trim().is_empty() { format!("Fans (LED {})", r.slot + 1) } else { r.name.clone() };
            info.kind = DeviceType::Fan;
            // A fan view is its own device: its light sits at the centre, so every
            // fan view runs the same frame of a per-device effect.
            info.zones = vec![Zone::single_at(&format!("LED {}", r.slot + 1), 0.5, 0.5)];
            out.push(Fusion2Usb { info, hub: self.hub.clone(), slots: vec![r.slot], key: self.key.clone() });
        }
        let rest: Vec<usize> = self.slots.iter().copied().filter(|i| !mine.iter().any(|r| r.slot == *i)).collect();
        if !rest.is_empty() {
            let mut board = self;
            board.info.zones = slot_zones(&rest);
            board.slots = rest;
            out.insert(0, board);
        }
        Ok(out)
    }
}

impl RgbController for Fusion2Usb {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn apply(&mut self, s: &DeviceState) -> Result<(), DriverError> {
        let m = mode_of(&self.info, s).clone();
        let brightness = if m.has_brightness { m.brightness_from_percent(s.brightness) as u8 } else { 255 };
        let speed = if m.has_speed { m.speed_from_percent(s.speed) as u16 } else { 0 };
        let colors = fit_colors(&s.colors, self.slots.len());
        let mut hub = self.hub.lock();
        for (&i, c) in self.slots.iter().zip(&colors) {
            hub.slots[i] = (m.value as u8, speed, brightness, *c);
        }
        hub.write(&self.slots)
    }

    fn set_leds(&mut self, colors: &[Rgb]) -> Result<(), DriverError> {
        let colors = fit_colors(colors, self.slots.len());
        self.hub.lock().direct(&self.slots, &colors)
    }

    fn flush(&mut self) -> Result<(), DriverError> {
        self.hub.lock().flush()
    }

    fn finder(&self) -> Option<(String, usize)> {
        Some((self.key.clone(), SLOTS))
    }

    fn finder_show(&mut self, slot: Option<usize>, c: Rgb) -> Result<(), DriverError> {
        let all: Vec<usize> = (0..SLOTS).collect();
        let colors: Vec<Rgb> = all.iter().map(|&i| if Some(i) == slot { c } else { Rgb::BLACK }).collect();
        self.hub.lock().direct(&all, &colors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controllers::testutil::{reference_blocks, Recorder};

    #[test]
    fn matches_openrgb_reference() {
        let reference = reference_blocks(include_str!("../../tests/reference/fusion2_usb.txt"));
        let mut rec = Recorder::default();
        let f = |rec: &mut Recorder, p: &[Packet]| rec.hid_features(&p.iter().map(|x| x.to_vec()).collect::<Vec<_>>());
        rec.section("constructor");
        f(&mut rec, &init_packets());
        let col = Rgb::new(0xFF, 0x10, 0x20);
        let mut mask = 0;
        rec.section("static red on led 0, brightness 255");
        let (p, z) = effect_packet(Some(0), EFFECT_STATIC, 0, 0xFF, false, col, 0x8297);
        mask |= z;
        f(&mut rec, &[p]);
        rec.section("pulse speed 3 on led 1");
        let (p, z) = effect_packet(Some(1), EFFECT_PULSE, 3, 0x80, false, col, 0x8297);
        mask |= z;
        f(&mut rec, &[p]);
        rec.section("colour cycle speed 2 all leds");
        let (p, z) = effect_packet(None, EFFECT_COLORCYCLE, 2, 0xFF, false, col, 0x8297);
        // OpenRGB replaces the mask with the all-LED value when led == -1.
        let _ = mask;
        mask = z;
        f(&mut rec, &[p]);
        rec.section("apply");
        f(&mut rec, &[apply_packet(mask)]);
        assert_eq!(rec.blocks(), reference);
    }

    #[test]
    fn split_makes_fan_views_and_turns_deleted_slots_off() {
        struct Shared(Arc<Mutex<Vec<Vec<u8>>>>, std::path::PathBuf);
        impl HidDevice for Shared {
            fn path(&self) -> &std::path::Path {
                &self.1
            }
            fn write(&mut self, d: &[u8]) -> Result<usize, DriverError> {
                Ok(d.len())
            }
            fn send_feature(&mut self, d: &[u8]) -> Result<usize, DriverError> {
                self.0.lock().push(d.to_vec());
                Ok(d.len())
            }
            fn get_feature(&mut self, b: &mut [u8]) -> Result<usize, DriverError> {
                Ok(b.len())
            }
            fn read_timeout(&mut self, _b: &mut [u8], _t: std::time::Duration) -> Result<usize, DriverError> {
                Ok(0)
            }
        }
        let log = Arc::new(Mutex::new(Vec::new()));
        let c = Fusion2Usb::open(Box::new(Shared(log.clone(), "/mock".into())), "f2".into(), "Board", 0x5702, "key".into()).unwrap();
        let role = |slot, name: &str, hidden| SlotRole { device: "key".into(), slot, name: name.into(), hidden };
        let roles = [role(3, "Front fans", false), role(6, "", true), SlotRole { device: "other".into(), ..role(0, "x", true) }];
        // Open enabled the headers' hardware effects, and its apply starts the gap.
        assert!(log.lock().iter().any(|p| p[..3] == [REPORT_ID, 0x32, 0]));
        log.lock().clear();
        let mut v = c.split(&roles).unwrap();
        // Deleted slot 6 was written static black; its apply waits out the gap after init's apply.
        assert_eq!(log.lock().len(), 1);
        std::thread::sleep(APPLY_GAP);
        v[0].flush().unwrap();
        let sent = log.lock().clone();
        assert_eq!(sent.len(), 2);
        assert_eq!(&sent[0][..2], &[REPORT_ID, 0x26]);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].info().kind, DeviceType::Motherboard);
        assert_eq!(v[0].info().zones.len(), 6);
        assert_eq!(v[1].info().name, "Front fans");
        assert_eq!(v[1].info().kind, DeviceType::Fan);
        // The fan view writes only its own slot (after the gap, so it applies at once).
        std::thread::sleep(APPLY_GAP);
        log.lock().clear();
        let mut st = v[1].info().default_state();
        st.colors = vec![Rgb::new(1, 2, 3)];
        v[1].apply(&st).unwrap();
        let sent = log.lock().clone();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0][1], 0x23);
        // Board and fan applying back to back: no waiting; the second apply is
        // merged and sent by flush once the gap has passed.
        std::thread::sleep(APPLY_GAP);
        log.lock().clear();
        let t = std::time::Instant::now();
        let st0 = v[0].info().default_state();
        v[0].apply(&st0).unwrap();
        v[1].apply(&st).unwrap();
        assert!(t.elapsed() < APPLY_GAP, "apply must not block");
        let applies = |log: &Mutex<Vec<Vec<u8>>>| -> Vec<u32> {
            log.lock().iter().filter(|p| p[1] == 0x28).map(|p| u32::from_le_bytes([p[2], p[3], p[4], p[5]])).collect()
        };
        assert_eq!(applies(&log), vec![0b1011_0111]);
        v[1].flush().unwrap();
        assert_eq!(applies(&log).len(), 1, "flush waits for the gap");
        std::thread::sleep(APPLY_GAP);
        v[1].flush().unwrap();
        assert_eq!(applies(&log), vec![0b1011_0111, 0b0000_1000]);
        // A change still pending when the controller goes away is sent on drop.
        v[1].apply(&st).unwrap();
        drop(v);
        assert_eq!(applies(&log).len(), 3);
    }
}
