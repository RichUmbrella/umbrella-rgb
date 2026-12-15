// SPDX-License-Identifier: GPL-2.0-or-later
//! Device detection.
//!
//! GPU safety rules (Gigabyte RGB Fusion 2):
//! 1. The card is found through sysfs: GPU vendor plus Gigabyte subsystem
//!    vendor 0x1458; device and subsystem IDs are read from
//!    `/sys/bus/pci/devices/*/`.
//! 2. Only I2C adapters that belong to that PCI device are considered, and on
//!    AMD only amdgpu's OEM bus (the one that carries the RGB controller).
//! 3. At the table address, a read-only transaction checks that something
//!    answers. Nothing is written yet.
//! 4. Only when the PCI IDs match a device-table entry exactly *and* the
//!    address answered is the address "positively identified". Then OpenRGB's
//!    identify query is sent and the reply checked.
//!    One approved exception: a `fusion2_blackwell_gpu` entry at 0x75 on the
//!    AMDGPU OEM bus stays silent to reads, so it skips step 3 and gets the
//!    identify query directly (still only on an exact PCI subsystem match).
//!    Colour writes always need the identify reply to match.
//! 5. A Gigabyte card that is not in the table gets no writes at all. It is
//!    reported, with a read-only register dump available on the debug screen.

use crate::controllers::{
    aura_usb::AuraUsb,
    corsair_lighting_node::CorsairLightingNode,
    fusion2_blackwell::{self, Fusion2Blackwell, Layout},
    fusion2_gpu::{self, Fusion2Gpu},
    fusion2_usb::Fusion2Usb,
    lianli::UniHub,
    logitech::LogitechHidpp,
    msi_mystic_light::MysticLight,
    nzxt_hue2::NzxtHue2,
    razer::Razer,
    smbus_ram::{CorsairVengeance, EneDram, KingstonFury},
    steelseries::Rival3,
};
use crate::hid::{self, HidDevice, HidInfo, LinuxHid};
use crate::i2c::{I2cBus, I2cProbe, Identification, LinuxI2cBus};
use crate::pci::{self, I2cAdapter, PciDevice};
use crate::tables::{DeviceTables, GpuEntry, UsbEntry};
use crate::usb::{self, LinuxUsb};
use crate::{DriverError, RgbController};
use std::path::PathBuf;
use std::sync::Arc;

pub const AMD_VENDOR: u16 = 0x1002;
pub const NVIDIA_VENDOR: u16 = 0x10DE;
pub const GIGABYTE_SUBSYSTEM: u16 = 0x1458;

/// A RAM kit the user told us about in Settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RamModule {
    /// `ene_dram`, `corsair_vengeance` or `kingston_fury`.
    pub controller: String,
    /// I2C adapter number (`/dev/i2c-N`).
    pub bus: u32,
    pub address: u8,
}

type BusOpener = Box<dyn Fn(&I2cAdapter) -> Result<Arc<dyn I2cBus>, DriverError> + Send + Sync>;
type HidOpener = Box<dyn Fn(&HidInfo) -> Result<Box<dyn HidDevice>, DriverError> + Send + Sync>;

pub struct DetectOptions {
    pub sysfs: PathBuf,
    pub dev: PathBuf,
    pub tables: DeviceTables,
    pub ram: Vec<RamModule>,
    pub open_bus: BusOpener,
    pub open_hid: HidOpener,
    pub usb_enabled: bool,
    /// Slots the user marked as fans or deleted (multi-slot controllers).
    pub slot_roles: Vec<umbrella_core::config::SlotRole>,
}

impl DetectOptions {
    pub fn system(tables: DeviceTables) -> Self {
        DetectOptions {
            sysfs: "/sys".into(),
            dev: "/dev".into(),
            tables,
            ram: Vec::new(),
            open_bus: Box::new(|a| Ok(Arc::new(LinuxI2cBus::open(&a.dev_path, &a.name)?) as Arc<dyn I2cBus>)),
            open_hid: Box::new(|h| Ok(Box::new(LinuxHid::open(&h.path)?) as Box<dyn HidDevice>)),
            usb_enabled: true,
            slot_roles: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoteLevel {
    Info,
    Warning,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub level: NoteLevel,
    pub text: String,
}

/// What happened while probing one GPU address (for the report and debug screen).
#[derive(Clone, Debug)]
pub struct GpuProbe {
    pub adapter: String,
    pub address: u8,
    pub controller: String,
    pub outcome: String,
}

#[derive(Clone, Debug)]
pub struct GpuFinding {
    pub pci: PciDevice,
    pub in_table: bool,
    pub names: Vec<String>,
    pub adapters: Vec<I2cAdapter>,
    pub probes: Vec<GpuProbe>,
}

#[derive(Default)]
pub struct DetectReport {
    pub controllers: Vec<Box<dyn RgbController>>,
    pub notes: Vec<Note>,
    /// Device nodes we could not open for lack of permission.
    pub permission_denied: Vec<String>,
    pub gpus: Vec<GpuFinding>,
}

impl DetectReport {
    fn info(&mut self, t: impl Into<String>) {
        self.notes.push(Note { level: NoteLevel::Info, text: t.into() });
    }
    fn warn(&mut self, t: impl Into<String>) {
        let t = t.into();
        log::warn!("{t}");
        self.notes.push(Note { level: NoteLevel::Warning, text: t });
    }
    fn failed(&mut self, what: &str, e: DriverError) {
        if e.is_permission() {
            self.permission_denied.push(what.to_string());
        } else {
            self.warn(format!("{what}: {e}"));
        }
    }
}

pub fn detect(opts: &DetectOptions) -> DetectReport {
    let mut r = DetectReport::default();
    let adapters = pci::enumerate_i2c(&opts.sysfs, &opts.dev);
    detect_gpus(opts, &adapters, &mut r);
    detect_hid(opts, &mut r);
    if opts.usb_enabled {
        detect_usb(opts, &mut r);
    }
    detect_ram(opts, &adapters, &mut r);
    r
}

fn gpu_adapters<'a>(pci: &PciDevice, adapters: &'a [I2cAdapter]) -> Vec<&'a I2cAdapter> {
    adapters
        .iter()
        .filter(|a| a.pci_slot.as_deref() == Some(pci.slot.as_str()))
        .filter(|a| if pci.vendor == AMD_VENDOR { a.is_amdgpu_oem() } else { a.is_nvidia() })
        .collect()
}

fn detect_gpus(opts: &DetectOptions, adapters: &[I2cAdapter], r: &mut DetectReport) {
    for pci in pci::enumerate_pci(&opts.sysfs) {
        if !pci.is_display() || !(pci.vendor == AMD_VENDOR || pci.vendor == NVIDIA_VENDOR) {
            continue;
        }
        if pci.subsystem_vendor != GIGABYTE_SUBSYSTEM {
            continue;
        }
        let entries: Vec<GpuEntry> =
            opts.tables.gpu_entries_for(pci.vendor, pci.device, pci.subsystem_vendor, pci.subsystem_device).into_iter().cloned().collect();
        let candidates = gpu_adapters(&pci, adapters);
        let mut finding = GpuFinding {
            pci: pci.clone(),
            in_table: !entries.is_empty(),
            names: entries.iter().map(|e| e.name.clone()).collect(),
            adapters: candidates.iter().map(|a| (*a).clone()).collect(),
            probes: Vec::new(),
        };
        if entries.is_empty() {
            r.warn(format!(
                "Gigabyte graphics card {} is not in the device table, so nothing will be written to it. \
                 Open Tools → GPU debug (read-only) and attach `umbrella-rgb gpu-info` output to a GitHub issue.",
                pci.id_line()
            ));
            r.gpus.push(finding);
            continue;
        }
        if candidates.is_empty() {
            if pci.vendor == AMD_VENDOR {
                let kernel = std::fs::read_to_string(opts.sysfs.join("../proc/sys/kernel/osrelease"))
                    .or_else(|_| std::fs::read_to_string("/proc/sys/kernel/osrelease"))
                    .unwrap_or_default();
                r.warn(format!(
                    "{}: amdgpu does not expose its RGB (OEM) I2C bus. This needs Linux 6.15 or newer \
                     (running {}) and the i2c-dev module. Graphics card lighting is unavailable until then.",
                    entries[0].name,
                    kernel.trim()
                ));
            } else {
                r.warn(format!("{}: no NVIDIA I2C adapter found (is i2c-dev loaded?).", entries[0].name));
            }
            r.gpus.push(finding);
            continue;
        }
        for entry in &entries {
            let mut done = false;
            for adapter in &candidates {
                let bus = match (opts.open_bus)(adapter) {
                    Ok(b) => b,
                    Err(e) => {
                        r.failed(&adapter.dev_path.display().to_string(), e);
                        continue;
                    }
                };
                let probe = I2cProbe::new(bus, entry.address);
                let mut rec = GpuProbe {
                    adapter: format!("{} ({})", adapter.dev_path.display(), adapter.name),
                    address: entry.address,
                    controller: entry.controller.clone(),
                    outcome: String::new(),
                };
                // The Blackwell-style controller on AMD cards stays silent until it gets
                // OpenRGB's identify query, so a read-only probe can never find it. For that
                // case only (exact PCI subsystem match, AMDGPU OEM bus, 0x75) send the same
                // query OpenRGB sends; colour writes still need the identify reply to match.
                let query_first = entry.controller == "fusion2_blackwell_gpu" && entry.address == 0x75 && adapter.is_amdgpu_oem();
                if !query_first && !probe.responds() {
                    rec.outcome = "no answer to read-only probe".into();
                    finding.probes.push(rec);
                    continue;
                }
                let id = Identification::new(format!(
                    "PCI {:04x}:{:04x} subsystem {:04x}:{:04x} matches '{}' ({}), address 0x{:02X} {} on {}",
                    pci.vendor,
                    pci.device,
                    pci.subsystem_vendor,
                    pci.subsystem_device,
                    entry.name,
                    if entry.verified { "verified" } else { "unverified table entry" },
                    entry.address,
                    if query_first { "gets OpenRGB's identify query" } else { "answered" },
                    adapter.name
                ));
                let dev = probe.clone().identified(id);
                let devid = format!("{}:{}:{:02x}", entry.controller, pci.slot, entry.address);
                let loc = format!("I2C {} 0x{:02X}", adapter.dev_path.display(), entry.address);
                let key = Some(pci.match_key());
                let opened: Result<Option<Box<dyn RgbController>>, DriverError> = match entry.controller.as_str() {
                    "fusion2_gpu" => {
                        let info = fusion2_gpu::build_info(devid, &entry.name, loc, key);
                        Fusion2Gpu::open(info, dev, probe).map(|o| o.map(|c| Box::new(c) as Box<dyn RgbController>))
                    }
                    "fusion2_blackwell_gpu" => {
                        let layout = Layout::parse(entry.layout.as_deref());
                        let info = fusion2_blackwell::build_info(devid, &entry.name, loc, key, layout);
                        Fusion2Blackwell::open(info, layout, dev, probe).map(|o| o.map(|c| Box::new(c) as Box<dyn RgbController>))
                    }
                    other => Err(DriverError::Invalid(format!("unknown GPU controller {other}"))),
                };
                match opened {
                    Ok(Some(c)) => {
                        rec.outcome = "identified, controller ready".into();
                        r.controllers.push(c);
                        done = true;
                    }
                    Ok(None) => rec.outcome = "answered, but the identify reply did not match this protocol".into(),
                    Err(e) => rec.outcome = format!("error: {e}"),
                }
                finding.probes.push(rec);
                if done {
                    break;
                }
            }
        }
        if !finding.probes.iter().any(|p| p.outcome.starts_with("identified")) {
            r.warn(format!(
                "{} was found but no RGB controller answered on its OEM I2C bus. The card may use a newer \
                 controller than OpenRGB documents; see Tools → GPU debug.",
                entries[0].name
            ));
        }
        r.gpus.push(finding);
    }
}

fn entry_matches(e: &UsbEntry, h: &HidInfo) -> bool {
    e.vid == h.vid
        && e.pid == h.pid
        && e.interface.is_none_or(|i| h.interface == Some(i))
        && e.usage_page.is_none_or(|u| h.usage_page.is_none() || h.usage_page == Some(u))
        && e.transport.as_deref() != Some("usb")
}

fn detect_hid(opts: &DetectOptions, r: &mut DetectReport) {
    let mut seen_devices = std::collections::HashSet::new();
    for h in hid::enumerate(&opts.sysfs, &opts.dev) {
        let Some(e) = opts.tables.usb.iter().find(|e| entry_matches(e, h_ref(&h))) else { continue };
        // One controller per physical device even if several interfaces match.
        if !seen_devices.insert((h.sys_path.clone(), e.controller.clone())) {
            continue;
        }
        let what = format!("{} ({})", e.name, h.path.display());
        let dev = match (opts.open_hid)(&h) {
            Ok(d) => d,
            Err(err) => {
                r.failed(&what, err);
                continue;
            }
        };
        let id = format!(
            "{}:{:04x}:{:04x}:{}",
            e.controller,
            h.vid,
            h.pid,
            h.sys_path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()
        );
        let key = h.match_key();
        if e.controller == "fusion2_usb" {
            match Fusion2Usb::open(dev, id, &e.name, e.pid, key).and_then(|c| c.split(&opts.slot_roles)) {
                Ok(views) => r.controllers.extend(views.into_iter().map(|v| Box::new(v) as Box<dyn RgbController>)),
                Err(err) => r.failed(&what, err),
            }
            continue;
        }
        let res: Result<Box<dyn RgbController>, DriverError> = match e.controller.as_str() {
            "aura_usb_mainboard" => AuraUsb::open(dev, id, &e.name, true, key).map(|c| Box::new(c) as _),
            "aura_usb_addressable" => AuraUsb::open(dev, id, &e.name, false, key).map(|c| Box::new(c) as _),
            "msi_mystic_light" => MysticLight::open(dev, id, &e.name, key).map(|c| Box::new(c) as _),
            "corsair_lighting_node" => CorsairLightingNode::open(dev, id, &e.name, e.channels.unwrap_or(2), key).map(|c| Box::new(c) as _),
            "razer" => Razer::open(dev, id, e, key).map(|c| Box::new(c) as _),
            "logitech_hidpp" => LogitechHidpp::open(dev, id, &e.name, key).map(|c| Box::new(c) as _),
            "steelseries_rival3" => Rival3::open(dev, id, &e.name, key).map(|c| Box::new(c) as _),
            "nzxt_hue2" => NzxtHue2::open(dev, id, &e.name, e.channels.unwrap_or(1), key).map(|c| Box::new(c) as _),
            other => Err(DriverError::Invalid(format!("no HID driver named {other}"))),
        };
        match res {
            Ok(c) => r.controllers.push(c),
            Err(err) => r.failed(&what, err),
        }
    }
}

fn h_ref(h: &HidInfo) -> &HidInfo {
    h
}

fn detect_usb(opts: &DetectOptions, r: &mut DetectReport) {
    for u in usb::enumerate(&opts.sysfs, &opts.dev) {
        let Some(e) = opts.tables.usb.iter().find(|e| e.vid == u.vid && e.pid == u.pid && e.transport.as_deref() == Some("usb")) else {
            continue;
        };
        let what = format!("{} ({})", e.name, u.dev_path.display());
        match LinuxUsb::open(&u.dev_path) {
            Ok(dev) => {
                let id = format!(
                    "{}:{:04x}:{:04x}:{}",
                    e.controller,
                    u.vid,
                    u.pid,
                    u.sys_path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()
                );
                let c = UniHub::open(
                    Box::new(dev),
                    id,
                    &e.name,
                    format!("USB {}", u.dev_path.display()),
                    format!("usb:{:04x}:{:04x}", u.vid, u.pid),
                );
                r.controllers.push(Box::new(c));
            }
            Err(err) => r.failed(&what, err),
        }
    }
}

fn detect_ram(opts: &DetectOptions, adapters: &[I2cAdapter], r: &mut DetectReport) {
    for m in &opts.ram {
        let Some(entry) = opts.tables.smbus.iter().find(|e| e.controller == m.controller && e.addresses.contains(&m.address)) else {
            r.warn(format!("Memory setting {} at 0x{:02X} is not a known address for that kit; ignored.", m.controller, m.address));
            continue;
        };
        let Some(adapter) = adapters.iter().find(|a| a.number == m.bus) else {
            r.warn(format!("Memory setting refers to /dev/i2c-{}, which does not exist.", m.bus));
            continue;
        };
        if !adapter.is_smbus_host() {
            r.warn(format!("/dev/i2c-{} ({}) is not a motherboard SMBus; memory setting ignored.", m.bus, adapter.name));
            continue;
        }
        let bus = match (opts.open_bus)(adapter) {
            Ok(b) => b,
            Err(e) => {
                r.failed(&adapter.dev_path.display().to_string(), e);
                continue;
            }
        };
        let probe = I2cProbe::new(bus, m.address);
        if !probe.responds() {
            r.warn(format!("Nothing answered at 0x{:02X} on {} for {}.", m.address, adapter.name, entry.name));
            continue;
        }
        let id = Identification::new(format!("user confirmed '{}' at 0x{:02X} on {}", entry.name, m.address, adapter.name));
        let dev = probe.identified(id);
        let slot = format!("0x{:02X}", m.address);
        let devid = format!("{}:{}:{:02x}", m.controller, m.bus, m.address);
        let res: Result<Box<dyn RgbController>, DriverError> = match m.controller.as_str() {
            "ene_dram" => EneDram::open(dev, devid, &slot, entry.leds).map(|c| Box::new(c) as _),
            "corsair_vengeance" => Ok(Box::new(CorsairVengeance::open(dev, devid, &slot))),
            "kingston_fury" => Ok(Box::new(KingstonFury::open(dev, devid, &slot, entry.leds))),
            other => Err(DriverError::Invalid(format!("unknown memory controller {other}"))),
        };
        match res {
            Ok(c) => r.controllers.push(c),
            Err(e) => r.failed(&entry.name, e),
        }
    }
    if opts.ram.is_empty() {
        r.info("Memory (RAM) lighting is off. It can be turned on in Settings once you choose your memory kit.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i2c::{I2cOp, MockI2cBus};
    use crate::pci::fake;

    fn opts_with(root: &std::path::Path, bus: Arc<MockI2cBus>) -> DetectOptions {
        let b2 = bus.clone();
        DetectOptions {
            sysfs: root.into(),
            dev: "/dev".into(),
            tables: DeviceTables::builtin(),
            ram: Vec::new(),
            open_bus: Box::new(move |_| Ok(b2.clone() as Arc<dyn I2cBus>)),
            open_hid: Box::new(|_| Err(DriverError::Unsupported)),
            usb_enabled: false,
            slot_roles: Vec::new(),
        }
    }

    /// The developer's card as OpenRGB lists it, with the Blackwell-style
    /// controller answering at 0x75 and nothing at 0x73.
    #[test]
    fn rx9070_gre_detected_on_blackwell_controller() {
        let t = tempfile::tempdir().unwrap();
        fake::gpu(
            t.path(),
            "0000:03:00.0",
            (0x1002, 0x7550, 0x1458, 0x242E),
            &[(3, "AMDGPU DM i2c hw bus 0"), (9, "AMDGPU DM i2c OEM bus")],
        );
        let bus = Arc::new(
            MockI2cBus::new("oem", &[0x75])
                .with_responder(|addr, last| (addr == 0x75 && last.first() == Some(&0x10)).then(|| vec![0x01, 0x02, 0x01, 0x00])),
        );
        let r = detect(&opts_with(t.path(), bus.clone()));
        assert_eq!(r.controllers.len(), 1, "{:?}", r.notes);
        assert_eq!(r.controllers[0].info().driver, "Gigabyte RGB Fusion 2 GPU (Blackwell-style)");
        assert_eq!(r.controllers[0].info().zones.len(), 4);
        // Nothing was written to 0x73 (no answer to the read-only probe).
        assert!(bus.writes().iter().all(|op| op.addr() == 0x75));
        assert_eq!(r.gpus[0].probes.len(), 2);
    }

    /// What the real card does: the controller NAKs plain reads until it gets
    /// OpenRGB's identify query. Only 0x75 may be queried; 0x73 stays untouched.
    #[test]
    fn rx9070_gre_found_when_controller_ignores_reads() {
        let t = tempfile::tempdir().unwrap();
        fake::gpu(t.path(), "0000:09:00.0", (0x1002, 0x7550, 0x1458, 0x242E), &[(6, "AMDGPU DM i2c OEM bus")]);
        let bus = Arc::new(
            MockI2cBus::new("oem", &[0x73, 0x75])
                .quiet_until_written()
                .with_responder(|addr, last| (addr == 0x75 && last.first() == Some(&0x10)).then(|| vec![0x01, 0x02, 0x01, 0x00])),
        );
        let r = detect(&opts_with(t.path(), bus.clone()));
        assert_eq!(r.controllers.len(), 1, "{:?}", r.notes);
        let writes = bus.writes();
        assert!(writes.iter().all(|op| op.addr() == 0x75), "{writes:?}");
        // The first write is exactly OpenRGB's 64-byte identify query.
        match &writes[0] {
            I2cOp::Write { data, .. } => {
                assert_eq!(data.len(), 64);
                assert_eq!(&data[..2], &[0x10, 0x01]);
                assert!(data[2..].iter().all(|b| *b == 0));
            }
            other => panic!("unexpected first write {other:?}"),
        }
    }

    #[test]
    fn classic_fusion2_controller_detected() {
        let t = tempfile::tempdir().unwrap();
        fake::gpu(t.path(), "0000:03:00.0", (0x1002, 0x7550, 0x1458, 0x242E), &[(9, "AMDGPU DM i2c OEM bus")]);
        let bus = Arc::new(
            MockI2cBus::new("oem", &[0x73]).with_responder(|_, last| (last.first() == Some(&0xAB)).then(|| vec![0xAB, 0x10, 0x52, 0x07])),
        );
        let r = detect(&opts_with(t.path(), bus));
        assert_eq!(r.controllers.len(), 1, "{:?}", r.notes);
        assert_eq!(r.controllers[0].info().driver, "Gigabyte RGB Fusion 2 GPU");
    }

    #[test]
    fn unknown_gigabyte_card_gets_no_writes() {
        let t = tempfile::tempdir().unwrap();
        // Same GPU, a subsystem ID that is not in the table (e.g. an AORUS variant).
        fake::gpu(t.path(), "0000:03:00.0", (0x1002, 0x7550, 0x1458, 0x9999), &[(9, "AMDGPU DM i2c OEM bus")]);
        let bus = Arc::new(MockI2cBus::new("oem", &[0x73, 0x75]));
        let r = detect(&opts_with(t.path(), bus.clone()));
        assert!(r.controllers.is_empty());
        assert!(bus.ops().is_empty(), "must not touch the bus: {:?}", bus.ops());
        assert!(r.notes.iter().any(|n| n.text.contains("not in the device table")));
    }

    #[test]
    fn only_oem_bus_is_probed() {
        let t = tempfile::tempdir().unwrap();
        fake::gpu(t.path(), "0000:03:00.0", (0x1002, 0x7550, 0x1458, 0x242E), &[(3, "AMDGPU DM i2c hw bus 0")]);
        let bus = Arc::new(MockI2cBus::new("hw", &[0x73, 0x75]));
        let r = detect(&opts_with(t.path(), bus.clone()));
        assert!(r.controllers.is_empty());
        assert!(bus.ops().is_empty());
        assert!(r.notes.iter().any(|n| n.text.contains("6.15")));
    }

    #[test]
    fn wrong_identify_reply_is_rejected() {
        let t = tempfile::tempdir().unwrap();
        fake::gpu(t.path(), "0000:03:00.0", (0x1002, 0x7550, 0x1458, 0x242E), &[(9, "AMDGPU DM i2c OEM bus")]);
        // Echoes the command back (DDC-style mirror): must not be accepted.
        let bus = Arc::new(MockI2cBus::new("oem", &[0x73]).with_responder(|_, last| Some(vec![last.first().copied().unwrap_or(0); 4])));
        let r = detect(&opts_with(t.path(), bus.clone()));
        assert!(r.controllers.is_empty());
        // Only the identify query was written, no lighting commands.
        assert!(bus.writes().iter().all(|op| matches!(op, crate::i2c::I2cOp::Write { data, .. } if data[0] == 0xAB || data[0] == 0x10)));
    }

    #[test]
    fn non_gigabyte_gpu_ignored() {
        let t = tempfile::tempdir().unwrap();
        fake::gpu(t.path(), "0000:03:00.0", (0x1002, 0x7550, 0x1DA2, 0xE489), &[(9, "AMDGPU DM i2c OEM bus")]);
        let bus = Arc::new(MockI2cBus::new("oem", &[0x73]));
        let r = detect(&opts_with(t.path(), bus.clone()));
        assert!(r.gpus.is_empty());
        assert!(bus.ops().is_empty());
    }
}
