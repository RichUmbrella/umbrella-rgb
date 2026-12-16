// SPDX-License-Identifier: GPL-2.0-or-later
//! "Unknown device" helper: lists HID devices no driver claims and I2C
//! addresses that answer, and builds a report to attach to a GitHub issue.
//!
//! The I2C scan is read-only and limited to addresses that appear in the
//! device tables (the "known list"); it never scans the whole bus.

use crate::hid;
use crate::i2c::{readonly_dump, I2cBus, I2cProbe, LinuxI2cBus};
use crate::pci::{self, I2cAdapter};
use crate::tables::DeviceTables;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct UnknownHid {
    pub vid: u16,
    pub pid: u16,
    pub name: String,
    pub interface: Option<u8>,
    pub usage_page: Option<u16>,
    pub path: String,
}

#[derive(Clone, Debug)]
pub struct I2cHit {
    pub adapter: String,
    pub address: u8,
}

/// Every I2C address any table mentions.
pub fn known_addresses(t: &DeviceTables) -> BTreeSet<u8> {
    t.gpu.iter().map(|e| e.address).chain(t.smbus.iter().flat_map(|e| e.addresses.iter().copied())).collect()
}

pub fn unknown_hid(sysfs: &Path, dev: &Path, t: &DeviceTables) -> Vec<UnknownHid> {
    hid::enumerate(sysfs, dev)
        .into_iter()
        .filter(|h| t.usb_entry(h.vid, h.pid).is_none())
        // Keyboards/mice with standard usage pages are usually not RGB controllers;
        // keep vendor-defined pages (0xFF00+) and anything without a page.
        .filter(|h| h.usage_page.is_none_or(|p| p >= 0xFF00 || p == 0x0C))
        .map(|h| UnknownHid {
            vid: h.vid,
            pid: h.pid,
            name: h.name.clone(),
            interface: h.interface,
            usage_page: h.usage_page,
            path: h.path.display().to_string(),
        })
        .collect()
}

/// Read-only scan of the known addresses on GPU OEM buses and SMBus hosts.
pub fn scan_i2c(adapters: &[I2cAdapter], t: &DeviceTables, open: &dyn Fn(&I2cAdapter) -> Option<Arc<dyn I2cBus>>) -> Vec<I2cHit> {
    let addrs = known_addresses(t);
    let mut hits = Vec::new();
    for a in adapters.iter().filter(|a| a.is_amdgpu_oem() || a.is_nvidia() || a.is_smbus_host()) {
        let Some(bus) = open(a) else { continue };
        for &addr in &addrs {
            if I2cProbe::new(bus.clone(), addr).responds() {
                hits.push(I2cHit { adapter: format!("{} ({})", a.dev_path.display(), a.name), address: addr });
            }
        }
    }
    hits
}

/// A memory controller address that answered on a motherboard SMBus, with
/// every table controller that uses that address.
#[derive(Clone, Debug, PartialEq)]
pub struct RamHit {
    pub bus: u32,
    pub address: u8,
    pub controllers: Vec<String>,
}

/// `umbrella-rgb ram-setup`: read-only probe of the memory addresses in the
/// SMBus table, on motherboard SMBus hosts only. Nothing is written.
pub fn scan_ram(adapters: &[I2cAdapter], t: &DeviceTables, open: &dyn Fn(&I2cAdapter) -> Option<Arc<dyn I2cBus>>) -> Vec<RamHit> {
    let addrs: BTreeSet<u8> = t.smbus.iter().flat_map(|e| e.addresses.iter().copied()).collect();
    let mut hits = Vec::new();
    for a in adapters.iter().filter(|a| a.is_smbus_host()) {
        let Some(bus) = open(a) else { continue };
        for &address in &addrs {
            if I2cProbe::new(bus.clone(), address).responds() {
                let mut controllers: Vec<String> =
                    t.smbus.iter().filter(|e| e.addresses.contains(&address)).map(|e| e.controller.clone()).collect();
                controllers.dedup();
                hits.push(RamHit { bus: a.number, address, controllers });
            }
        }
    }
    hits
}

/// `umbrella-rgb gpu-info`: PCI IDs of every graphics card, in the form the
/// device table wants, plus its I2C adapters. No bus access at all.
pub fn gpu_info(sysfs: &Path, dev: &Path, t: &DeviceTables) -> String {
    let adapters = pci::enumerate_i2c(sysfs, dev);
    let mut out = String::new();
    let gpus: Vec<_> = pci::enumerate_pci(sysfs).into_iter().filter(|p| p.is_display()).collect();
    if gpus.is_empty() {
        out.push_str("No graphics cards found in /sys/bus/pci/devices.\n");
    }
    for p in gpus {
        out.push_str(&format!("GPU {}\n", p.id_line()));
        let entries = t.gpu_entries_for(p.vendor, p.device, p.subsystem_vendor, p.subsystem_device);
        if entries.is_empty() {
            out.push_str("  Not in the device table. Template for drivers/devices/gpu.toml:\n");
            out.push_str(&format!(
                "  [[gpu]]\n  name = \"<card name>\"\n  controller = \"fusion2_blackwell_gpu\"  # or fusion2_gpu\n  layout = \"gaming\"\n  vendor = 0x{:04X}\n  device = 0x{:04X}\n  subsystem_vendor = 0x{:04X}\n  subsystem_device = 0x{:04X}\n  address = 0x75  # from the debug screen\n",
                p.vendor, p.device, p.subsystem_vendor, p.subsystem_device
            ));
        }
        for e in entries {
            out.push_str(&format!(
                "  Table: {} → {} at 0x{:02X}{}\n",
                e.name,
                e.controller,
                e.address,
                if e.verified { " (verified)" } else { " (unverified: please confirm and report)" }
            ));
        }
        for a in adapters.iter().filter(|a| a.pci_slot.as_deref() == Some(p.slot.as_str())) {
            out.push_str(&format!(
                "  I2C {} \"{}\"{}\n",
                a.dev_path.display(),
                a.name,
                if a.is_amdgpu_oem() { "  <- RGB bus" } else { "" }
            ));
        }
    }
    out
}

/// Read-only register dumps for the GPU debug screen: every known GPU address
/// on the OEM buses of Gigabyte cards.
pub fn gpu_debug_dump(sysfs: &Path, dev: &Path, t: &DeviceTables) -> String {
    let adapters = pci::enumerate_i2c(sysfs, dev);
    let mut out = gpu_info(sysfs, dev, t);
    let gpu_addrs: BTreeSet<u8> = t.gpu.iter().map(|e| e.address).collect();
    for p in pci::enumerate_pci(sysfs).into_iter().filter(|p| p.is_display() && p.subsystem_vendor == 0x1458) {
        for a in adapters.iter().filter(|a| a.pci_slot.as_deref() == Some(p.slot.as_str()) && (a.is_amdgpu_oem() || a.is_nvidia())) {
            match LinuxI2cBus::open(&a.dev_path, &a.name) {
                Ok(bus) => {
                    let bus: Arc<dyn I2cBus> = Arc::new(bus);
                    for &addr in &gpu_addrs {
                        let pr = I2cProbe::new(bus.clone(), addr);
                        if pr.responds() {
                            out.push('\n');
                            out.push_str(&readonly_dump(&pr));
                        }
                    }
                }
                Err(e) => out.push_str(&format!("\n{}: {e}\n", a.dev_path.display())),
            }
        }
    }
    out
}

pub fn report(sysfs: &Path, dev: &Path, t: &DeviceTables) -> String {
    let mut out = String::from("# Umbrella RGB device report\n\n");
    out.push_str(&format!("Umbrella RGB {}\n", env!("CARGO_PKG_VERSION")));
    if let Ok(k) = std::fs::read_to_string("/proc/sys/kernel/osrelease") {
        out.push_str(&format!("Kernel {}\n", k.trim()));
    }
    if let Ok(os) = std::fs::read_to_string("/etc/os-release") {
        if let Some(l) = os.lines().find(|l| l.starts_with("PRETTY_NAME=")) {
            out.push_str(&format!("OS {}\n", l.trim_start_matches("PRETTY_NAME=").trim_matches('"')));
        }
    }
    out.push_str("\n## Graphics cards\n");
    out.push_str(&gpu_info(sysfs, dev, t));
    out.push_str("\n## Unrecognised HID devices\n");
    let hids = unknown_hid(sysfs, dev, t);
    if hids.is_empty() {
        out.push_str("none\n");
    }
    for h in hids {
        out.push_str(&format!(
            "{:04x}:{:04x} \"{}\" interface {:?} usage page {} ({})\n",
            h.vid,
            h.pid,
            h.name,
            h.interface,
            h.usage_page.map(|p| format!("0x{p:04X}")).unwrap_or_else(|| "?".into()),
            h.path
        ));
    }
    out.push_str("\n## I2C addresses that answer (read-only scan of known addresses)\n");
    let adapters = pci::enumerate_i2c(sysfs, dev);
    let hits = scan_i2c(&adapters, t, &|a| LinuxI2cBus::open(&a.dev_path, &a.name).ok().map(|b| Arc::new(b) as Arc<dyn I2cBus>));
    if hits.is_empty() {
        out.push_str("none (or no permission; run the first-time setup)\n");
    }
    for h in hits {
        out.push_str(&format!("{} 0x{:02X}\n", h.adapter, h.address));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i2c::MockI2cBus;
    use crate::pci::fake;

    #[test]
    fn scan_is_read_only_and_limited() {
        let t = DeviceTables::builtin();
        let adapters = vec![I2cAdapter { dev_path: "/dev/i2c-9".into(), number: 9, name: "AMDGPU DM i2c OEM bus".into(), pci_slot: None }];
        let bus = Arc::new(MockI2cBus::new("oem", &[0x75, 0x3C]));
        let b2 = bus.clone();
        let hits = scan_i2c(&adapters, &t, &|_| Some(b2.clone() as Arc<dyn I2cBus>));
        assert_eq!(hits.len(), 1); // 0x3C is not on the known list, so never probed
        assert_eq!(hits[0].address, 0x75);
        assert!(bus.writes().is_empty());
        assert!(bus.ops().iter().all(|o| known_addresses(&t).contains(&o.addr())));
    }

    #[test]
    fn ram_scan_is_read_only_and_names_candidates() {
        let t = DeviceTables::builtin();
        let adapters = vec![
            I2cAdapter { dev_path: "/dev/i2c-1".into(), number: 1, name: "SMBus PIIX4 adapter port 0 at 0b00".into(), pci_slot: None },
            I2cAdapter { dev_path: "/dev/i2c-9".into(), number: 9, name: "AMDGPU DM i2c OEM bus".into(), pci_slot: None },
        ];
        // 0x50 is an SPD EEPROM: not on the memory list, so never touched.
        let bus = Arc::new(MockI2cBus::new("smbus", &[0x50, 0x5A, 0x61, 0x71]));
        let b2 = bus.clone();
        let hits = scan_ram(&adapters, &t, &|a| a.is_smbus_host().then(|| b2.clone() as Arc<dyn I2cBus>));
        let got: Vec<_> = hits.iter().map(|h| (h.bus, h.address, h.controllers.join(","))).collect();
        assert_eq!(
            got,
            vec![
                (1, 0x5A, "corsair_vengeance,kingston_fury".to_string()), // shared range: the user must choose
                (1, 0x61, "kingston_fury".to_string()),                   // Kingston Fury DDR5
                (1, 0x71, "ene_dram".to_string()),
            ]
        );
        assert!(bus.writes().is_empty());
        assert!(bus.ops().iter().all(|o| o.addr() != 0x50));
    }

    #[test]
    fn gpu_info_template_for_unknown_card() {
        let tmp = tempfile::tempdir().unwrap();
        fake::gpu(tmp.path(), "0000:03:00.0", (0x1002, 0x7550, 0x1458, 0x1234), &[(9, "AMDGPU DM i2c OEM bus")]);
        let s = gpu_info(tmp.path(), Path::new("/dev"), &DeviceTables::builtin());
        assert!(s.contains("subsystem_device = 0x1234"));
        assert!(s.contains("<- RGB bus"));
    }
}
