// SPDX-License-Identifier: GPL-2.0-or-later
//! PCI device and I2C adapter discovery through sysfs.

use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PciDevice {
    /// e.g. `0000:03:00.0`
    pub slot: String,
    pub vendor: u16,
    pub device: u16,
    pub subsystem_vendor: u16,
    pub subsystem_device: u16,
    pub class: u32,
    pub sys_path: PathBuf,
}

impl PciDevice {
    pub fn is_display(&self) -> bool {
        (self.class >> 16) == 0x03
    }

    pub fn match_key(&self) -> String {
        format!("pci:{:04x}:{:04x}:{:04x}:{:04x}", self.vendor, self.device, self.subsystem_vendor, self.subsystem_device)
    }

    /// The `lspci -nn` style ID line, for reports and the device table.
    pub fn id_line(&self) -> String {
        format!(
            "{} [{:04x}:{:04x}] subsystem [{:04x}:{:04x}]",
            self.slot, self.vendor, self.device, self.subsystem_vendor, self.subsystem_device
        )
    }
}

fn read_hex(p: &Path) -> Option<u32> {
    let s = fs::read_to_string(p).ok()?;
    u32::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok()
}

pub fn enumerate_pci(sysfs: &Path) -> Vec<PciDevice> {
    let base = sysfs.join("bus/pci/devices");
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(&base) else { return out };
    for e in rd.flatten() {
        let p = base.join(e.file_name());
        let get = |n: &str| read_hex(&p.join(n));
        if let (Some(v), Some(d)) = (get("vendor"), get("device")) {
            out.push(PciDevice {
                slot: e.file_name().to_string_lossy().into(),
                vendor: v as u16,
                device: d as u16,
                subsystem_vendor: get("subsystem_vendor").unwrap_or(0) as u16,
                subsystem_device: get("subsystem_device").unwrap_or(0) as u16,
                class: get("class").unwrap_or(0),
                sys_path: fs::canonicalize(&p).unwrap_or(p),
            });
        }
    }
    out.sort_by(|a, b| a.slot.cmp(&b.slot));
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct I2cAdapter {
    /// `/dev/i2c-N`
    pub dev_path: PathBuf,
    pub number: u32,
    pub name: String,
    /// PCI device this adapter hangs off, if any.
    pub pci_slot: Option<String>,
}

impl I2cAdapter {
    /// amdgpu's OEM bus, the one that carries the RGB controller. Names from
    /// OpenRGB `i2c_amd_gpu.h` (kernel 6.15+).
    pub fn is_amdgpu_oem(&self) -> bool {
        self.name.starts_with("AMDGPU DM i2c OEM bus") || self.name.starts_with("AMDGPU i2c bit bus OEM 0x97")
    }

    pub fn is_amdgpu(&self) -> bool {
        self.name.starts_with("AMDGPU")
    }

    pub fn is_nvidia(&self) -> bool {
        self.name.starts_with("NVIDIA i2c adapter")
    }

    /// Motherboard SMBus host controllers.
    pub fn is_smbus_host(&self) -> bool {
        self.name.starts_with("SMBus PIIX4") || self.name.starts_with("SMBus I801") || self.name.starts_with("SMBus nForce2")
    }
}

/// List I2C adapters with the PCI device each belongs to.
pub fn enumerate_i2c(sysfs: &Path, dev: &Path) -> Vec<I2cAdapter> {
    let base = sysfs.join("bus/i2c/devices");
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(&base) else { return out };
    for e in rd.flatten() {
        let fname = e.file_name().to_string_lossy().to_string();
        let Some(num) = fname.strip_prefix("i2c-").and_then(|n| n.parse::<u32>().ok()) else { continue };
        let p = base.join(&fname);
        let name = fs::read_to_string(p.join("name")).map(|s| s.trim().to_string()).unwrap_or_default();
        if name == "DPMST" {
            continue; // DisplayPort MST, removable; OpenRGB skips these too.
        }
        let real = fs::canonicalize(&p).unwrap_or(p);
        out.push(I2cAdapter { dev_path: dev.join(&fname), number: num, name, pci_slot: nearest_pci(&real) });
    }
    out.sort_by_key(|a| a.number);
    out
}

/// Walk up the sysfs path to the nearest directory that has PCI vendor/device files.
fn nearest_pci(path: &Path) -> Option<String> {
    let mut cur = path.parent();
    while let Some(p) = cur {
        if p.join("vendor").exists() && p.join("device").exists() && p.join("class").exists() {
            return p.file_name().map(|n| n.to_string_lossy().into());
        }
        cur = p.parent();
    }
    None
}

#[cfg(test)]
pub(crate) mod fake {
    //! Builds a fake sysfs tree for tests.
    use std::fs;
    use std::path::Path;

    pub fn gpu(root: &Path, slot: &str, ids: (u16, u16, u16, u16), adapters: &[(u32, &str)]) {
        let pci = root.join("devices/pci0000:00").join(slot);
        fs::create_dir_all(&pci).unwrap();
        fs::write(pci.join("vendor"), format!("0x{:04x}\n", ids.0)).unwrap();
        fs::write(pci.join("device"), format!("0x{:04x}\n", ids.1)).unwrap();
        fs::write(pci.join("subsystem_vendor"), format!("0x{:04x}\n", ids.2)).unwrap();
        fs::write(pci.join("subsystem_device"), format!("0x{:04x}\n", ids.3)).unwrap();
        fs::write(pci.join("class"), "0x030000\n").unwrap();
        let bus = root.join("bus/pci/devices");
        fs::create_dir_all(&bus).unwrap();
        std::os::unix::fs::symlink(&pci, bus.join(slot)).unwrap();
        let i2c = root.join("bus/i2c/devices");
        fs::create_dir_all(&i2c).unwrap();
        for (n, name) in adapters {
            let a = pci.join(format!("i2c-{n}"));
            fs::create_dir_all(&a).unwrap();
            fs::write(a.join("name"), format!("{name}\n")).unwrap();
            std::os::unix::fs::symlink(&a, i2c.join(format!("i2c-{n}"))).unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_gpu_and_its_adapters() {
        let t = tempfile::tempdir().unwrap();
        fake::gpu(
            t.path(),
            "0000:03:00.0",
            (0x1002, 0x7550, 0x1458, 0x242E),
            &[(4, "AMDGPU DM i2c hw bus 0"), (7, "AMDGPU DM i2c OEM bus")],
        );
        let pci = enumerate_pci(t.path());
        assert_eq!(pci.len(), 1);
        assert_eq!(pci[0].match_key(), "pci:1002:7550:1458:242e");
        assert!(pci[0].is_display());
        let i2c = enumerate_i2c(t.path(), Path::new("/dev"));
        assert_eq!(i2c.len(), 2);
        assert_eq!(i2c[1].pci_slot.as_deref(), Some("0000:03:00.0"));
        assert!(i2c[1].is_amdgpu_oem());
        assert!(!i2c[0].is_amdgpu_oem());
        assert_eq!(i2c[1].dev_path, Path::new("/dev/i2c-7"));
    }
}
