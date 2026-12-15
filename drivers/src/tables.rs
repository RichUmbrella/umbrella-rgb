// SPDX-License-Identifier: GPL-2.0-or-later
//! Device tables loaded from `drivers/devices/*.toml` (embedded at build
//! time) plus optional user files in `~/.config/umbrella-rgb/devices/`.

use serde::Deserialize;
use std::path::Path;

pub const GPU_TOML: &str = include_str!("../devices/gpu.toml");
pub const USB_TOML: &str = include_str!("../devices/usb.toml");
pub const SMBUS_TOML: &str = include_str!("../devices/smbus.toml");

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct GpuEntry {
    pub name: String,
    pub controller: String,
    #[serde(default)]
    pub layout: Option<String>,
    pub vendor: u16,
    pub device: u16,
    pub subsystem_vendor: u16,
    pub subsystem_device: u16,
    pub address: u8,
    #[serde(default)]
    pub verified: bool,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct UsbEntry {
    pub controller: String,
    pub name: String,
    pub vid: u16,
    pub pid: u16,
    #[serde(default)]
    pub interface: Option<u8>,
    #[serde(default)]
    pub usage_page: Option<u16>,
    #[serde(default)]
    pub channels: Option<u8>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub matrix: Option<String>,
    #[serde(default)]
    pub transaction_id: Option<u8>,
    #[serde(default)]
    pub led_id: Option<u8>,
    #[serde(default)]
    pub rows: Option<u8>,
    #[serde(default)]
    pub cols: Option<u8>,
    #[serde(default)]
    pub transport: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct SmbusEntry {
    pub controller: String,
    pub name: String,
    pub addresses: Vec<u8>,
    pub leds: u8,
}

#[derive(Debug, Default, Deserialize)]
struct File {
    #[serde(default)]
    gpu: Vec<GpuEntry>,
    #[serde(default)]
    usb: Vec<UsbEntry>,
    #[serde(default)]
    smbus: Vec<SmbusEntry>,
}

#[derive(Clone, Debug, Default)]
pub struct DeviceTables {
    pub gpu: Vec<GpuEntry>,
    pub usb: Vec<UsbEntry>,
    pub smbus: Vec<SmbusEntry>,
}

impl DeviceTables {
    /// The built-in tables.
    pub fn builtin() -> Self {
        let mut t = DeviceTables::default();
        for src in [GPU_TOML, USB_TOML, SMBUS_TOML] {
            t.merge(toml::from_str(src).expect("built-in device table is valid TOML"));
        }
        t
    }

    /// Built-in tables plus every `*.toml` in `dir` (user additions).
    pub fn load(user_dir: Option<&Path>) -> Self {
        let mut t = Self::builtin();
        if let Some(dir) = user_dir {
            if let Ok(rd) = std::fs::read_dir(dir) {
                for e in rd.flatten() {
                    let p = e.path();
                    if p.extension().and_then(|x| x.to_str()) != Some("toml") {
                        continue;
                    }
                    match std::fs::read_to_string(&p).map(|s| toml::from_str::<File>(&s)) {
                        Ok(Ok(f)) => {
                            log::info!("loaded user device table {}", p.display());
                            t.merge(f);
                        }
                        Ok(Err(e)) => log::warn!("{}: {e}", p.display()),
                        Err(e) => log::warn!("{}: {e}", p.display()),
                    }
                }
            }
        }
        t
    }

    fn merge(&mut self, f: File) {
        self.gpu.extend(f.gpu);
        self.usb.extend(f.usb);
        self.smbus.extend(f.smbus);
    }

    pub fn gpu_entries_for(&self, v: u16, d: u16, sv: u16, sd: u16) -> Vec<&GpuEntry> {
        self.gpu.iter().filter(|e| e.vendor == v && e.device == d && e.subsystem_vendor == sv && e.subsystem_device == sd).collect()
    }

    pub fn usb_entry(&self, vid: u16, pid: u16) -> Option<&UsbEntry> {
        self.usb.iter().find(|e| e.vid == vid && e.pid == pid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_tables_parse() {
        let t = DeviceTables::builtin();
        assert!(t.gpu.len() > 100);
        assert!(t.usb.len() > 100);
        assert_eq!(t.smbus.len(), 4);
    }

    #[test]
    fn rx9070_gre_is_listed_for_both_controllers() {
        let t = DeviceTables::builtin();
        let e = t.gpu_entries_for(0x1002, 0x7550, 0x1458, 0x242E);
        assert_eq!(e.len(), 2);
        assert!(e.iter().any(|x| x.controller == "fusion2_gpu" && x.address == 0x73));
        assert!(e.iter().any(|x| x.controller == "fusion2_blackwell_gpu" && x.address == 0x75 && x.layout.as_deref() == Some("gaming")));
        assert!(e.iter().all(|x| !x.verified));
    }

    #[test]
    fn all_controllers_are_known() {
        let t = DeviceTables::builtin();
        let known = crate::KNOWN_CONTROLLERS;
        for c in t.gpu.iter().map(|e| &e.controller).chain(t.usb.iter().map(|e| &e.controller)).chain(t.smbus.iter().map(|e| &e.controller))
        {
            assert!(known.contains(&c.as_str()), "unknown controller {c}");
        }
    }

    #[test]
    fn user_tables_merge() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("mine.toml"),
            "[[usb]]\ncontroller = \"razer\"\nname = \"Niche\"\nvid = 0x1532\npid = 0xFFFF\nmatrix=\"extended\"\nrows=1\ncols=1\n",
        )
        .unwrap();
        std::fs::write(d.path().join("broken.toml"), "not toml [").unwrap();
        let t = DeviceTables::load(Some(d.path()));
        assert!(t.usb_entry(0x1532, 0xFFFF).is_some());
    }
}
