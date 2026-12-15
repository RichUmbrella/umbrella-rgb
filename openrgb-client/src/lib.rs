// SPDX-License-Identifier: GPL-2.0-or-later
//! Client for the OpenRGB SDK network protocol (default 127.0.0.1:6742).
//!
//! Packet layout follows OpenRGB's `NetworkProtocol.h` and
//! `RGBController::GetDeviceDescriptionData` (protocol versions 0 to 4;
//! newer servers talk the older version to older clients).
//! OpenRGB is GPL-2.0-or-later; thank you, OpenRGB contributors.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;
use umbrella_core::{ColorMode, DeviceInfo, DeviceState, DeviceType, Led, Mode, Rgb, Zone, ZoneType};

pub const DEFAULT_PORT: u16 = 6742;
/// Highest protocol version this client speaks.
pub const CLIENT_PROTOCOL: u32 = 4;
pub const MAGIC: &[u8; 4] = b"ORGB";

pub const REQUEST_CONTROLLER_COUNT: u32 = 0;
pub const REQUEST_CONTROLLER_DATA: u32 = 1;
pub const REQUEST_PROTOCOL_VERSION: u32 = 40;
pub const SET_CLIENT_NAME: u32 = 50;
pub const DEVICE_LIST_UPDATED: u32 = 100;
pub const RESIZE_ZONE: u32 = 1000;
pub const UPDATE_LEDS: u32 = 1050;
pub const UPDATE_ZONE_LEDS: u32 = 1051;
pub const SET_CUSTOM_MODE: u32 = 1100;
pub const UPDATE_MODE: u32 = 1101;
pub const SAVE_MODE: u32 = 1102;

pub const MODE_FLAG_HAS_SPEED: u32 = 1 << 0;
pub const MODE_FLAG_HAS_DIRECTION_LR: u32 = 1 << 1;
pub const MODE_FLAG_HAS_DIRECTION_UD: u32 = 1 << 2;
pub const MODE_FLAG_HAS_DIRECTION_HV: u32 = 1 << 3;
pub const MODE_FLAG_HAS_BRIGHTNESS: u32 = 1 << 4;
pub const MODE_FLAG_HAS_PER_LED_COLOR: u32 = 1 << 5;
pub const MODE_FLAG_HAS_MODE_SPECIFIC_COLOR: u32 = 1 << 6;
pub const MODE_FLAG_MANUAL_SAVE: u32 = 1 << 8;
pub const MODE_FLAG_AUTOMATIC_SAVE: u32 = 1 << 9;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("OpenRGB server: {0}")]
    Io(#[from] std::io::Error),
    #[error("OpenRGB sent an invalid packet: {0}")]
    Protocol(String),
}

pub type Result<T> = std::result::Result<T, Error>;

// ---------------------------------------------------------------------------
// Wire structures
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct OrgbMode {
    pub name: String,
    pub value: i32,
    pub flags: u32,
    pub speed_min: u32,
    pub speed_max: u32,
    pub brightness_min: u32,
    pub brightness_max: u32,
    pub colors_min: u32,
    pub colors_max: u32,
    pub speed: u32,
    pub brightness: u32,
    pub direction: u32,
    pub color_mode: u32,
    pub colors: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OrgbZone {
    pub name: String,
    pub kind: i32,
    pub leds_min: u32,
    pub leds_max: u32,
    pub leds_count: u32,
    pub matrix: Option<(u32, u32, Vec<u32>)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OrgbDevice {
    pub kind: i32,
    pub name: String,
    pub vendor: String,
    pub description: String,
    pub version: String,
    pub serial: String,
    pub location: String,
    pub active_mode: i32,
    pub modes: Vec<OrgbMode>,
    pub zones: Vec<OrgbZone>,
    pub leds: Vec<String>,
    pub colors: Vec<u32>,
}

struct Cursor<'a> {
    b: &'a [u8],
    p: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.p + n > self.b.len() {
            return Err(Error::Protocol(format!("truncated at byte {} (need {n})", self.p)));
        }
        let s = &self.b[self.p..self.p + n];
        self.p += n;
        Ok(s)
    }
    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn i32(&mut self) -> Result<i32> {
        Ok(self.u32()? as i32)
    }
    fn string(&mut self) -> Result<String> {
        let n = self.u16()? as usize;
        let s = self.take(n)?;
        let s = s.strip_suffix(&[0]).unwrap_or(s);
        Ok(String::from_utf8_lossy(s).into_owned())
    }
}

fn parse_mode(c: &mut Cursor, v: u32) -> Result<OrgbMode> {
    let name = c.string()?;
    let value = c.i32()?;
    let flags = c.u32()?;
    let speed_min = c.u32()?;
    let speed_max = c.u32()?;
    let (brightness_min, brightness_max) = if v >= 3 { (c.u32()?, c.u32()?) } else { (0, 0) };
    let colors_min = c.u32()?;
    let colors_max = c.u32()?;
    let speed = c.u32()?;
    let brightness = if v >= 3 { c.u32()? } else { 0 };
    let direction = c.u32()?;
    let color_mode = c.u32()?;
    let n = c.u16()? as usize;
    let colors = (0..n).map(|_| c.u32()).collect::<Result<_>>()?;
    Ok(OrgbMode {
        name,
        value,
        flags,
        speed_min,
        speed_max,
        brightness_min,
        brightness_max,
        colors_min,
        colors_max,
        speed,
        brightness,
        direction,
        color_mode,
        colors,
    })
}

fn parse_zone(c: &mut Cursor, v: u32) -> Result<OrgbZone> {
    let name = c.string()?;
    let kind = c.i32()?;
    let leds_min = c.u32()?;
    let leds_max = c.u32()?;
    let leds_count = c.u32()?;
    let mlen = c.u16()? as usize;
    let matrix = if mlen > 0 {
        let h = c.u32()?;
        let w = c.u32()?;
        let n = (mlen.saturating_sub(8)) / 4;
        let map = (0..n).map(|_| c.u32()).collect::<Result<_>>()?;
        Some((h, w, map))
    } else {
        None
    };
    if v >= 4 {
        let segs = c.u16()?;
        for _ in 0..segs {
            c.string()?;
            c.i32()?;
            c.u32()?;
            c.u32()?;
        }
    }
    if v >= 5 {
        c.u32()?; // zone flags
    }
    Ok(OrgbZone { name, kind, leds_min, leds_max, leds_count, matrix })
}

/// Parse a REQUEST_CONTROLLER_DATA reply (including its leading data size).
pub fn parse_device(buf: &[u8], v: u32) -> Result<OrgbDevice> {
    let mut c = Cursor { b: buf, p: 0 };
    let _size = c.u32()?;
    let kind = c.i32()?;
    let name = c.string()?;
    let vendor = if v >= 1 { c.string()? } else { String::new() };
    let description = c.string()?;
    let version = c.string()?;
    let serial = c.string()?;
    let location = c.string()?;
    let nmodes = c.u16()?;
    let active_mode = c.i32()?;
    let modes = (0..nmodes).map(|_| parse_mode(&mut c, v)).collect::<Result<_>>()?;
    let nzones = c.u16()?;
    let zones = (0..nzones).map(|_| parse_zone(&mut c, v)).collect::<Result<_>>()?;
    let nleds = c.u16()?;
    let mut leds = Vec::new();
    for _ in 0..nleds {
        leds.push(c.string()?);
        c.u32()?; // led value
    }
    let ncolors = c.u16()?;
    let colors = (0..ncolors).map(|_| c.u32()).collect::<Result<_>>()?;
    Ok(OrgbDevice { kind, name, vendor, description, version, serial, location, active_mode, modes, zones, leds, colors })
}

/// Serialise a mode description (used by UPDATEMODE/SAVEMODE).
pub fn encode_mode(m: &OrgbMode, v: u32) -> Vec<u8> {
    let mut b = Vec::new();
    let name = m.name.as_bytes();
    b.extend(((name.len() + 1) as u16).to_le_bytes());
    b.extend(name);
    b.push(0);
    b.extend(m.value.to_le_bytes());
    b.extend(m.flags.to_le_bytes());
    b.extend(m.speed_min.to_le_bytes());
    b.extend(m.speed_max.to_le_bytes());
    if v >= 3 {
        b.extend(m.brightness_min.to_le_bytes());
        b.extend(m.brightness_max.to_le_bytes());
    }
    b.extend(m.colors_min.to_le_bytes());
    b.extend(m.colors_max.to_le_bytes());
    b.extend(m.speed.to_le_bytes());
    if v >= 3 {
        b.extend(m.brightness.to_le_bytes());
    }
    b.extend(m.direction.to_le_bytes());
    b.extend(m.color_mode.to_le_bytes());
    b.extend((m.colors.len() as u16).to_le_bytes());
    for c in &m.colors {
        b.extend(c.to_le_bytes());
    }
    b
}

pub fn header(dev: u32, id: u32, size: u32) -> [u8; 16] {
    let mut h = [0u8; 16];
    h[..4].copy_from_slice(MAGIC);
    h[4..8].copy_from_slice(&dev.to_le_bytes());
    h[8..12].copy_from_slice(&id.to_le_bytes());
    h[12..16].copy_from_slice(&size.to_le_bytes());
    h
}

/// UPDATELEDS payload: data size, colour count, colours (0x00BBGGRR).
pub fn encode_update_leds(colors: &[Rgb]) -> Vec<u8> {
    let size = 4 + 2 + 4 * colors.len();
    let mut b = Vec::with_capacity(size);
    b.extend((size as u32).to_le_bytes());
    b.extend((colors.len() as u16).to_le_bytes());
    for c in colors {
        b.extend(c.to_openrgb().to_le_bytes());
    }
    b
}

/// UPDATEMODE / SAVEMODE payload: data size, mode index, mode description.
pub fn encode_update_mode(index: i32, m: &OrgbMode, v: u32) -> Vec<u8> {
    let desc = encode_mode(m, v);
    let size = 4 + 4 + desc.len();
    let mut b = Vec::with_capacity(size);
    b.extend((size as u32).to_le_bytes());
    b.extend(index.to_le_bytes());
    b.extend(desc);
    b
}

// ---------------------------------------------------------------------------
// Conversion to the Umbrella device model
// ---------------------------------------------------------------------------

impl OrgbDevice {
    pub fn to_info(&self, index: u32, server: &str) -> DeviceInfo {
        let modes = self
            .modes
            .iter()
            .map(|m| {
                let f = m.flags;
                let mut mode = Mode::simple(&m.name, m.value as u32);
                mode.color_mode = match m.color_mode {
                    1 => ColorMode::PerLed,
                    2 => ColorMode::ModeSpecific,
                    _ => ColorMode::None,
                };
                if f & MODE_FLAG_HAS_PER_LED_COLOR != 0 && mode.color_mode == ColorMode::None {
                    mode.color_mode = ColorMode::PerLed;
                }
                mode.colors_min = m.colors_min;
                mode.colors_max = m.colors_max;
                if f & MODE_FLAG_HAS_SPEED != 0 {
                    mode = mode.speed(m.speed_min, m.speed_max);
                }
                if f & MODE_FLAG_HAS_BRIGHTNESS != 0 {
                    mode = mode.brightness(m.brightness_min, m.brightness_max);
                }
                mode.has_direction = f & (MODE_FLAG_HAS_DIRECTION_LR | MODE_FLAG_HAS_DIRECTION_UD | MODE_FLAG_HAS_DIRECTION_HV) != 0;
                mode.can_save = f & (MODE_FLAG_MANUAL_SAVE | MODE_FLAG_AUTOMATIC_SAVE) != 0;
                mode.is_direct = m.name.eq_ignore_ascii_case("direct");
                mode
            })
            .collect();
        let mut led_i = 0usize;
        let nz = self.zones.len().max(1) as f32;
        let zones = self
            .zones
            .iter()
            .enumerate()
            .map(|(zi, z)| {
                let count = z.leds_count as usize;
                let leds: Vec<Led> = (0..count)
                    .map(|i| {
                        let name = self.leds.get(led_i + i).cloned().unwrap_or_else(|| format!("{} {}", z.name, i + 1));
                        let (x, y) = match &z.matrix {
                            Some((h, w, map)) => map
                                .iter()
                                .position(|&v| v as usize == i)
                                .map(|p| (((p as u32 % w) as f32 + 0.5) / *w as f32, ((p as u32 / w) as f32 + 0.5) / *h as f32))
                                .unwrap_or((0.5, 0.5)),
                            None => ((i as f32 + 0.5) / count.max(1) as f32, (zi as f32 + 0.5) / nz),
                        };
                        Led { name, x, y }
                    })
                    .collect();
                led_i += count;
                Zone {
                    name: z.name.clone(),
                    kind: match z.kind {
                        0 => ZoneType::Single,
                        2 => ZoneType::Matrix,
                        _ => ZoneType::Linear,
                    },
                    leds,
                }
            })
            .collect();
        let kind = DeviceType::from_openrgb(self.kind);
        let (px, py) = default_position(kind);
        DeviceInfo {
            id: format!("openrgb:{server}:{index}:{}", self.name),
            name: self.name.clone(),
            vendor: self.vendor.clone(),
            kind,
            location: format!("OpenRGB {server}: {}", self.location),
            driver: "OpenRGB".into(),
            match_key: Some(self.location.clone()),
            zones,
            modes,
            physical_x: px,
            physical_y: py,
            min_write_interval_ms: 0,
        }
    }
}

pub fn default_position(k: DeviceType) -> (f32, f32) {
    match k {
        DeviceType::Gpu => (0.5, 0.55),
        DeviceType::Dram => (0.65, 0.25),
        DeviceType::Motherboard => (0.4, 0.35),
        DeviceType::Fan | DeviceType::Cooler => (0.9, 0.4),
        DeviceType::Keyboard | DeviceType::Mouse | DeviceType::Mousemat => (0.5, 0.95),
        DeviceType::LedStrip | DeviceType::Case => (0.2, 0.5),
        _ => (0.5, 0.5),
    }
}

// ---------------------------------------------------------------------------
// Client
// ---------------------------------------------------------------------------

pub struct Client {
    stream: TcpStream,
    pub protocol: u32,
    pub server: String,
    /// Set when the server announced that its device list changed.
    pub list_changed: bool,
}

impl Client {
    pub fn connect(host: &str, port: u16, name: &str) -> Result<Self> {
        let addr = (host, port).to_socket_addrs()?.next().ok_or_else(|| Error::Protocol(format!("cannot resolve {host}")))?;
        let stream = TcpStream::connect_timeout(&addr, Duration::from_millis(500))?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        stream.set_write_timeout(Some(Duration::from_secs(2)))?;
        let mut c = Client { stream, protocol: 0, server: format!("{host}:{port}"), list_changed: false };
        let mut n = name.as_bytes().to_vec();
        n.push(0);
        c.send(0, SET_CLIENT_NAME, &n)?;
        c.send(0, REQUEST_PROTOCOL_VERSION, &CLIENT_PROTOCOL.to_le_bytes())?;
        // Protocol-0 servers never answer this request.
        c.stream.set_read_timeout(Some(Duration::from_millis(500)))?;
        c.protocol = match c.recv(REQUEST_PROTOCOL_VERSION) {
            Ok(b) if b.len() >= 4 => u32::from_le_bytes(b[..4].try_into().unwrap()).min(CLIENT_PROTOCOL),
            _ => 0,
        };
        c.stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        log::info!("OpenRGB server {} speaks protocol {}", c.server, c.protocol);
        Ok(c)
    }

    fn send(&mut self, dev: u32, id: u32, payload: &[u8]) -> Result<()> {
        let mut b = header(dev, id, payload.len() as u32).to_vec();
        b.extend_from_slice(payload);
        self.stream.write_all(&b)?;
        Ok(())
    }

    /// Read packets until one with `want` arrives (notifications are noted).
    fn recv(&mut self, want: u32) -> Result<Vec<u8>> {
        loop {
            let mut h = [0u8; 16];
            self.stream.read_exact(&mut h)?;
            if &h[..4] != MAGIC {
                return Err(Error::Protocol("bad magic".into()));
            }
            let id = u32::from_le_bytes(h[8..12].try_into().unwrap());
            let size = u32::from_le_bytes(h[12..16].try_into().unwrap()) as usize;
            if size > 8 * 1024 * 1024 {
                return Err(Error::Protocol(format!("packet of {size} bytes")));
            }
            let mut body = vec![0u8; size];
            self.stream.read_exact(&mut body)?;
            if id == want {
                return Ok(body);
            }
            if id == DEVICE_LIST_UPDATED {
                self.list_changed = true;
            }
        }
    }

    pub fn controller_count(&mut self) -> Result<u32> {
        self.send(0, REQUEST_CONTROLLER_COUNT, &[])?;
        let b = self.recv(REQUEST_CONTROLLER_COUNT)?;
        b.get(..4).map(|x| u32::from_le_bytes(x.try_into().unwrap())).ok_or_else(|| Error::Protocol("short count".into()))
    }

    pub fn controller(&mut self, index: u32) -> Result<OrgbDevice> {
        let payload = if self.protocol >= 1 { self.protocol.to_le_bytes().to_vec() } else { Vec::new() };
        self.send(index, REQUEST_CONTROLLER_DATA, &payload)?;
        let b = self.recv(REQUEST_CONTROLLER_DATA)?;
        parse_device(&b, self.protocol)
    }

    pub fn devices(&mut self) -> Result<Vec<OrgbDevice>> {
        self.list_changed = false;
        let n = self.controller_count()?;
        (0..n).map(|i| self.controller(i)).collect()
    }

    pub fn update_leds(&mut self, index: u32, colors: &[Rgb]) -> Result<()> {
        self.send(index, UPDATE_LEDS, &encode_update_leds(colors))
    }

    pub fn set_custom_mode(&mut self, index: u32) -> Result<()> {
        self.send(index, SET_CUSTOM_MODE, &[])
    }

    pub fn update_mode(&mut self, index: u32, mode_index: i32, m: &OrgbMode) -> Result<()> {
        let p = encode_update_mode(mode_index, m, self.protocol);
        self.send(index, UPDATE_MODE, &p)
    }

    pub fn save_mode(&mut self, index: u32, mode_index: i32, m: &OrgbMode) -> Result<()> {
        let p = encode_update_mode(mode_index, m, self.protocol);
        self.send(index, SAVE_MODE, &p)
    }
}

/// Map an Umbrella state onto an OpenRGB mode description.
pub fn mode_for_state(dev: &OrgbDevice, s: &DeviceState) -> Option<OrgbMode> {
    let mut m = dev.modes.get(s.mode)?.clone();
    let map = |pct: u8, a: u32, b: u32| umbrella_core::device::map_percent(pct, a, b);
    if m.flags & MODE_FLAG_HAS_SPEED != 0 {
        m.speed = map(s.speed, m.speed_min, m.speed_max);
    }
    if m.flags & MODE_FLAG_HAS_BRIGHTNESS != 0 {
        m.brightness = map(s.brightness, m.brightness_min, m.brightness_max);
    }
    if m.color_mode == 2 && !s.mode_colors.is_empty() {
        let n = s.mode_colors.len().clamp(m.colors_min.max(1) as usize, m.colors_max.max(1) as usize);
        m.colors = (0..n).map(|i| s.mode_colors.get(i).or(s.mode_colors.last()).unwrap().to_openrgb()).collect();
    }
    if m.flags & (MODE_FLAG_HAS_DIRECTION_LR | MODE_FLAG_HAS_DIRECTION_UD | MODE_FLAG_HAS_DIRECTION_HV) != 0 {
        m.direction = s.direction_reverse as u32;
    }
    Some(m)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn s(b: &mut Vec<u8>, t: &str) {
        b.extend(((t.len() + 1) as u16).to_le_bytes());
        b.extend(t.as_bytes());
        b.push(0);
    }

    /// A device description laid out exactly as OpenRGB's
    /// GetDeviceDescriptionData writes it for protocol 4.
    fn sample_device(v: u32) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend(2i32.to_le_bytes()); // DEVICE_TYPE_GPU
        s(&mut b, "Test GPU");
        if v >= 1 {
            s(&mut b, "Gigabyte");
        }
        s(&mut b, "desc");
        s(&mut b, "1.0");
        s(&mut b, "");
        s(&mut b, "I2C: AMDGPU DM i2c OEM bus, address 0x75");
        b.extend(2u16.to_le_bytes());
        b.extend(1i32.to_le_bytes());
        let direct = OrgbMode {
            name: "Direct".into(),
            value: 0,
            flags: MODE_FLAG_HAS_PER_LED_COLOR | MODE_FLAG_HAS_BRIGHTNESS,
            speed_min: 0,
            speed_max: 0,
            brightness_min: 1,
            brightness_max: 10,
            colors_min: 0,
            colors_max: 0,
            speed: 0,
            brightness: 10,
            direction: 0,
            color_mode: 1,
            colors: vec![],
        };
        let shift = OrgbMode {
            name: "Color Shift".into(),
            value: 8,
            flags: MODE_FLAG_HAS_SPEED | MODE_FLAG_HAS_MODE_SPECIFIC_COLOR | MODE_FLAG_MANUAL_SAVE,
            speed_min: 1,
            speed_max: 6,
            colors_min: 1,
            colors_max: 8,
            color_mode: 2,
            colors: vec![0x0000FF, 0x00FF00],
            ..direct.clone()
        };
        b.extend(encode_mode(&direct, v));
        b.extend(encode_mode(&shift, v));
        b.extend(2u16.to_le_bytes()); // zones
        for (name, count) in [("Fans", 3u32), ("Side", 1)] {
            s(&mut b, name);
            b.extend(1i32.to_le_bytes());
            b.extend(count.to_le_bytes());
            b.extend(count.to_le_bytes());
            b.extend(count.to_le_bytes());
            b.extend(0u16.to_le_bytes()); // no matrix
            if v >= 4 {
                b.extend(0u16.to_le_bytes()); // no segments
            }
        }
        b.extend(4u16.to_le_bytes());
        for i in 0..4u32 {
            s(&mut b, &format!("LED {i}"));
            b.extend(i.to_le_bytes());
        }
        b.extend(4u16.to_le_bytes());
        for c in [0x0000FFu32, 0x00FF00, 0xFF0000, 0xFFFFFF] {
            b.extend(c.to_le_bytes());
        }
        let mut out = ((b.len() + 4) as u32).to_le_bytes().to_vec();
        out.extend(b);
        out
    }

    #[test]
    fn parse_all_protocol_versions() {
        for v in 0..=CLIENT_PROTOCOL {
            let d = parse_device(&sample_device(v), v).unwrap();
            assert_eq!(d.name, "Test GPU");
            assert_eq!(d.modes.len(), 2);
            assert_eq!(d.modes[1].colors, vec![0x0000FF, 0x00FF00]);
            assert_eq!(d.zones[0].leds_count, 3);
            assert_eq!(d.colors.len(), 4);
            let info = d.to_info(0, "localhost");
            assert_eq!(info.led_count(), 4);
            assert_eq!(info.kind, DeviceType::Gpu);
            assert!(info.modes[0].is_direct);
            assert_eq!(info.modes[1].color_mode, ColorMode::ModeSpecific);
        }
    }

    #[test]
    fn truncated_packets_are_errors() {
        let full = sample_device(4);
        for cut in [3, 10, full.len() / 2, full.len() - 1] {
            assert!(parse_device(&full[..cut], 4).is_err());
        }
    }

    #[test]
    fn update_leds_layout() {
        let p = encode_update_leds(&[Rgb::new(1, 2, 3)]);
        assert_eq!(p, vec![10, 0, 0, 0, 1, 0, 1, 2, 3, 0]);
        assert_eq!(&header(3, UPDATE_LEDS, 10), b"ORGB\x03\0\0\0\x1a\x04\0\0\x0a\0\0\0");
    }

    #[test]
    fn mode_mapping_from_state() {
        let d = parse_device(&sample_device(4), 4).unwrap();
        let st = DeviceState { mode: 1, speed: 100, brightness: 50, direction_reverse: false, colors: vec![], mode_colors: vec![Rgb::RED] };
        let m = mode_for_state(&d, &st).unwrap();
        assert_eq!(m.speed, 6);
        assert_eq!(m.colors, vec![Rgb::RED.to_openrgb()]);
    }

    /// End-to-end against a fake server speaking the protocol.
    #[test]
    fn client_talks_to_fake_server() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let srv = std::thread::spawn(move || {
            let (mut st, _) = l.accept().unwrap();
            let mut got = Vec::new();
            loop {
                let mut h = [0u8; 16];
                if st.read_exact(&mut h).is_err() {
                    break;
                }
                let dev = u32::from_le_bytes(h[4..8].try_into().unwrap());
                let id = u32::from_le_bytes(h[8..12].try_into().unwrap());
                let n = u32::from_le_bytes(h[12..16].try_into().unwrap()) as usize;
                let mut body = vec![0; n];
                st.read_exact(&mut body).unwrap();
                got.push((dev, id, body.clone()));
                let reply = |st: &mut TcpStream, id: u32, p: &[u8]| {
                    st.write_all(&header(0, id, p.len() as u32)).unwrap();
                    st.write_all(p).unwrap();
                };
                match id {
                    REQUEST_PROTOCOL_VERSION => {
                        // Announce a list change first; the client must skip it.
                        reply(&mut st, DEVICE_LIST_UPDATED, &[]);
                        reply(&mut st, id, &5u32.to_le_bytes())
                    }
                    REQUEST_CONTROLLER_COUNT => reply(&mut st, id, &1u32.to_le_bytes()),
                    REQUEST_CONTROLLER_DATA => reply(&mut st, id, &sample_device(4)),
                    UPDATE_LEDS => break,
                    _ => {}
                }
            }
            got
        });
        let mut c = Client::connect("127.0.0.1", port, "Umbrella RGB").unwrap();
        assert_eq!(c.protocol, 4); // min(server 5, client 4)
        assert!(c.list_changed);
        let devs = c.devices().unwrap();
        assert_eq!(devs.len(), 1);
        c.update_leds(0, &[Rgb::RED; 4]).unwrap();
        let got = srv.join().unwrap();
        assert_eq!(got[0].1, SET_CLIENT_NAME);
        assert_eq!(got[0].2, b"Umbrella RGB\0");
        assert_eq!(got.last().unwrap().1, UPDATE_LEDS);
    }
}
