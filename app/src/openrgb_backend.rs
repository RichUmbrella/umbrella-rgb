// SPDX-License-Identifier: GPL-2.0-or-later
//! Devices from a running OpenRGB server, exposed as `RgbController`s.

use openrgb_client::{mode_for_state, Client, OrgbDevice};
use parking_lot::Mutex;
use std::path::Path;
use std::sync::Arc;
use umbrella_core::{DeviceInfo, DeviceState, Rgb};
use umbrella_drivers::{DriverError, RgbController};

pub struct OpenRgbDevice {
    client: Arc<Mutex<Client>>,
    index: u32,
    dev: OrgbDevice,
    info: DeviceInfo,
    in_direct: bool,
}

fn net(e: openrgb_client::Error) -> DriverError {
    DriverError::Protocol(e.to_string())
}

impl RgbController for OpenRgbDevice {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn read_state(&mut self) -> Option<DeviceState> {
        let mut s = self.info.default_state();
        s.mode = self.dev.active_mode.max(0) as usize;
        s.colors = self.dev.colors.iter().map(|c| Rgb::from_openrgb(*c)).collect();
        s.fit_to(&self.info);
        Some(s)
    }

    fn apply(&mut self, s: &DeviceState) -> Result<(), DriverError> {
        let m = mode_for_state(&self.dev, s).ok_or_else(|| DriverError::Invalid("mode out of range".into()))?;
        let mut c = self.client.lock();
        c.update_mode(self.index, s.mode as i32, &m).map_err(net)?;
        self.in_direct = self.info.modes.get(s.mode).is_some_and(|m| m.is_direct);
        if self.info.modes.get(s.mode).is_some_and(|m| m.color_mode == umbrella_core::ColorMode::PerLed) {
            c.update_leds(self.index, &s.colors).map_err(net)?;
        }
        Ok(())
    }

    fn set_leds(&mut self, colors: &[Rgb]) -> Result<(), DriverError> {
        let mut c = self.client.lock();
        if !self.in_direct {
            match self.info.direct_mode() {
                Some(i) if self.info.modes[i].is_direct => {
                    let m = self.dev.modes[i].clone();
                    c.update_mode(self.index, i as i32, &m).map_err(net)?;
                }
                _ => c.set_custom_mode(self.index).map_err(net)?,
            }
            self.in_direct = true;
        }
        let n = self.info.led_count();
        let fill = colors.last().copied().unwrap_or_default();
        let v: Vec<Rgb> = (0..n).map(|i| colors.get(i).copied().unwrap_or(fill)).collect();
        c.update_leds(self.index, &v).map_err(net)
    }

    fn save_to_device(&mut self) -> Result<(), DriverError> {
        let s = self.read_state().unwrap_or_else(|| self.info.default_state());
        let m = mode_for_state(&self.dev, &s).ok_or(DriverError::Unsupported)?;
        self.client.lock().save_mode(self.index, s.mode as i32, &m).map_err(net)
    }

    fn supports_save(&self) -> bool {
        self.info.modes.iter().any(|m| m.can_save)
    }
}

pub type Connection = (Arc<Mutex<Client>>, Vec<Box<dyn RgbController>>);

/// Connect and list the server's devices. `None` if no server is running.
pub fn connect(host: &str, port: u16) -> Option<Connection> {
    let mut client = match Client::connect(host, port, "Umbrella RGB") {
        Ok(c) => c,
        Err(e) => {
            log::info!("OpenRGB server not available at {host}:{port}: {e}");
            return None;
        }
    };
    let devs = match client.devices() {
        Ok(d) => d,
        Err(e) => {
            log::warn!("OpenRGB device list failed: {e}");
            return None;
        }
    };
    let server = client.server.clone();
    let client = Arc::new(Mutex::new(client));
    let out = devs
        .into_iter()
        .enumerate()
        .map(|(i, dev)| {
            let info = dev.to_info(i as u32, &server);
            Box::new(OpenRgbDevice { client: client.clone(), index: i as u32, dev, info, in_direct: false }) as Box<dyn RgbController>
        })
        .collect();
    Some((client, out))
}

/// Keys that identify the physical device behind an OpenRGB location string,
/// in the same form native drivers use (`usb:vvvv:pppp`, `i2c-addr:0xNN`).
pub fn location_keys(location: &str, sysfs: &Path) -> Vec<String> {
    let mut keys = Vec::new();
    if let Some(rest) = location.strip_prefix("HID: ") {
        let node = rest.trim().rsplit('/').next().unwrap_or("");
        let uevent = sysfs.join("class/hidraw").join(node).join("device/uevent");
        if let Ok(s) = std::fs::read_to_string(uevent) {
            if let Some(id) = s.lines().find_map(|l| l.strip_prefix("HID_ID=")) {
                let p: Vec<&str> = id.split(':').collect();
                if p.len() == 3 {
                    let v = u32::from_str_radix(p[1], 16).unwrap_or(0);
                    let d = u32::from_str_radix(p[2], 16).unwrap_or(0);
                    keys.push(format!("usb:{:04x}:{:04x}", v as u16, d as u16));
                }
            }
        }
    }
    if let Some(pos) = location.find("address 0x") {
        let hex = &location[pos + 8..pos + 12.min(location.len() - pos)];
        if let Ok(a) = u8::from_str_radix(hex.trim_start_matches("0x").trim(), 16) {
            keys.push(format!("i2c-addr:0x{a:02x}"));
        }
    }
    keys
}

/// Keys for a native device: its match key plus its I2C address if any.
pub fn native_keys(info: &DeviceInfo) -> Vec<String> {
    let mut k: Vec<String> = info.match_key.iter().cloned().collect();
    if let Some(pos) = info.location.rfind(" 0x") {
        if let Ok(a) = u8::from_str_radix(info.location[pos + 3..].trim(), 16) {
            k.push(format!("i2c-addr:0x{a:02x}"));
        }
    }
    k
}

/// Is this OpenRGB device the same hardware as one of the native devices?
pub fn is_duplicate(orgb: &DeviceInfo, natives: &[&DeviceInfo], sysfs: &Path) -> bool {
    let loc = orgb.match_key.clone().unwrap_or_default();
    let keys = location_keys(&loc, sysfs);
    natives.iter().any(|n| {
        let nk = native_keys(n);
        keys.iter().any(|k| {
            nk.contains(k)
                // I2C addresses are only unique per device type (GPU vs RAM).
                && (!k.starts_with("i2c-addr") || n.kind == orgb.kind)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use umbrella_core::DeviceType;

    fn info(kind: DeviceType, loc: &str, key: Option<&str>) -> DeviceInfo {
        DeviceInfo {
            id: "x".into(),
            name: "x".into(),
            vendor: "v".into(),
            kind,
            location: loc.into(),
            driver: "d".into(),
            match_key: key.map(String::from),
            zones: vec![],
            modes: vec![],
            physical_x: 0.0,
            physical_y: 0.0,
            min_write_interval_ms: 0,
        }
    }

    #[test]
    fn gpu_duplicate_by_address() {
        let native = info(DeviceType::Gpu, "I2C /dev/i2c-9 0x75", Some("pci:1002:7550:1458:242e"));
        let orgb = info(DeviceType::Gpu, "", Some("I2C: AMDGPU DM i2c OEM bus, address 0x75"));
        assert!(is_duplicate(&orgb, &[&native], Path::new("/nonexistent")));
        let ram = info(DeviceType::Dram, "", Some("I2C: PIIX4, address 0x75"));
        assert!(!is_duplicate(&ram, &[&native], Path::new("/nonexistent")));
    }

    #[test]
    fn hid_duplicate_by_vid_pid() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join("class/hidraw/hidraw4/device");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("uevent"), "HID_ID=0003:00000B05:000018F3\n").unwrap();
        let native = info(DeviceType::Motherboard, "HID /dev/hidraw4", Some("usb:0b05:18f3"));
        let orgb = info(DeviceType::Motherboard, "", Some("HID: /dev/hidraw4"));
        assert!(is_duplicate(&orgb, &[&native], t.path()));
    }
}
