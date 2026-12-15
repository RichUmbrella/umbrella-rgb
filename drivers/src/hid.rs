// SPDX-License-Identifier: GPL-2.0-or-later
//! Generic USB HID layer on Linux hidraw (no libhidapi/libudev needed).
//!
//! Buffer conventions match hidapi (and so OpenRGB): byte 0 of every output
//! or feature report is the report ID, or 0 for devices without report IDs.

use crate::DriverError;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Operations a HID driver needs. Mocked in tests.
pub trait HidDevice: Send {
    fn path(&self) -> &Path;
    /// Send an output report (hidapi `hid_write`).
    fn write(&mut self, data: &[u8]) -> Result<usize, DriverError>;
    /// Send a feature report (hidapi `hid_send_feature_report`).
    fn send_feature(&mut self, data: &[u8]) -> Result<usize, DriverError>;
    /// Get a feature report; `buf[0]` must hold the report ID.
    fn get_feature(&mut self, buf: &mut [u8]) -> Result<usize, DriverError>;
    /// Read an input report with a timeout. Returns 0 on timeout.
    fn read_timeout(&mut self, buf: &mut [u8], timeout: Duration) -> Result<usize, DriverError>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HidInfo {
    pub path: PathBuf,
    pub vid: u16,
    pub pid: u16,
    /// USB interface number, if the device is on USB.
    pub interface: Option<u8>,
    /// First top-level usage page from the report descriptor.
    pub usage_page: Option<u16>,
    pub usage: Option<u16>,
    pub name: String,
    /// sysfs path of the USB device (for de-duplication and hot-plug).
    pub sys_path: PathBuf,
}

impl HidInfo {
    pub fn match_key(&self) -> String {
        format!("usb:{:04x}:{:04x}", self.vid, self.pid)
    }
}

/// List hidraw devices from sysfs. `sysfs` is normally `/sys`, `dev` is `/dev`.
pub fn enumerate(sysfs: &Path, dev: &Path) -> Vec<HidInfo> {
    let class = sysfs.join("class/hidraw");
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(&class) else { return out };
    for entry in rd.flatten() {
        let node = entry.file_name().to_string_lossy().to_string();
        let device = class.join(&node).join("device");
        let Ok(uevent) = fs::read_to_string(device.join("uevent")) else { continue };
        let mut vid = 0;
        let mut pid = 0;
        let mut name = String::new();
        for line in uevent.lines() {
            if let Some(v) = line.strip_prefix("HID_ID=") {
                // bus:vendor:product, each hex
                let parts: Vec<&str> = v.split(':').collect();
                if parts.len() == 3 {
                    vid = u32::from_str_radix(parts[1], 16).unwrap_or(0) as u16;
                    pid = u32::from_str_radix(parts[2], 16).unwrap_or(0) as u16;
                }
            } else if let Some(v) = line.strip_prefix("HID_NAME=") {
                name = v.to_string();
            }
        }
        let real = fs::canonicalize(&device).unwrap_or(device.clone());
        // .../usbX/X-Y/X-Y:1.N/0003:VVVV:PPPP.NNNN -> interface dir is the parent.
        let iface_dir = real.parent().map(Path::to_path_buf).unwrap_or_default();
        let interface = fs::read_to_string(iface_dir.join("bInterfaceNumber")).ok().and_then(|s| u8::from_str_radix(s.trim(), 16).ok());
        let usb_dir = iface_dir.parent().map(Path::to_path_buf).unwrap_or_default();
        let (usage_page, usage) = fs::read(device.join("report_descriptor")).map(|d| first_usage(&d)).unwrap_or((None, None));
        out.push(HidInfo { path: dev.join(&node), vid, pid, interface, usage_page, usage, name, sys_path: usb_dir });
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// Parse the first Usage Page and Usage items of a HID report descriptor.
pub fn first_usage(desc: &[u8]) -> (Option<u16>, Option<u16>) {
    let mut i = 0;
    let mut page = None;
    let mut usage = None;
    while i < desc.len() {
        let prefix = desc[i];
        if prefix == 0xFE {
            // long item
            let len = *desc.get(i + 1).unwrap_or(&0) as usize;
            i += 3 + len;
            continue;
        }
        let size = match prefix & 0x03 {
            3 => 4,
            n => n as usize,
        };
        let mut val: u32 = 0;
        for k in 0..size {
            val |= (*desc.get(i + 1 + k).unwrap_or(&0) as u32) << (8 * k);
        }
        match prefix & 0xFC {
            0x04 if page.is_none() => page = Some(val as u16),
            0x08 if usage.is_none() => usage = Some(val as u16),
            0xA0 => break, // first Collection: we have what we need
            _ => {}
        }
        i += 1 + size;
    }
    (page, usage)
}

const fn ioc(dir: u32, ty: u32, nr: u32, size: u32) -> libc::c_ulong {
    ((dir << 30) | (size << 16) | (ty << 8) | nr) as libc::c_ulong
}
const IOC_RW: u32 = 3;
fn hidiocsfeature(len: usize) -> libc::c_ulong {
    ioc(IOC_RW, b'H' as u32, 0x06, len as u32)
}
fn hidiocgfeature(len: usize) -> libc::c_ulong {
    ioc(IOC_RW, b'H' as u32, 0x07, len as u32)
}

pub struct LinuxHid {
    file: File,
    path: PathBuf,
}

impl LinuxHid {
    pub fn open(path: &Path) -> Result<Self, DriverError> {
        let file =
            OpenOptions::new().read(true).write(true).open(path).map_err(|e| DriverError::io(format!("open {}", path.display()), e))?;
        Ok(LinuxHid { file, path: path.into() })
    }
}

impl HidDevice for LinuxHid {
    fn path(&self) -> &Path {
        &self.path
    }
    fn write(&mut self, data: &[u8]) -> Result<usize, DriverError> {
        self.file.write(data).map_err(|e| DriverError::io(format!("write {}", self.path.display()), e))
    }
    fn send_feature(&mut self, data: &[u8]) -> Result<usize, DriverError> {
        let mut buf = data.to_vec();
        // SAFETY: buffer length matches the size encoded in the ioctl number.
        let r = unsafe { libc::ioctl(self.file.as_raw_fd(), hidiocsfeature(buf.len()), buf.as_mut_ptr()) };
        if r < 0 {
            return Err(DriverError::io(format!("feature report {}", self.path.display()), std::io::Error::last_os_error()));
        }
        Ok(r as usize)
    }
    fn get_feature(&mut self, buf: &mut [u8]) -> Result<usize, DriverError> {
        // SAFETY: as above.
        let r = unsafe { libc::ioctl(self.file.as_raw_fd(), hidiocgfeature(buf.len()), buf.as_mut_ptr()) };
        if r < 0 {
            return Err(DriverError::io(format!("get feature {}", self.path.display()), std::io::Error::last_os_error()));
        }
        Ok(r as usize)
    }
    fn read_timeout(&mut self, buf: &mut [u8], timeout: Duration) -> Result<usize, DriverError> {
        let mut pfd = libc::pollfd { fd: self.file.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: single valid pollfd.
        let r = unsafe { libc::poll(&mut pfd, 1, timeout.as_millis().min(i32::MAX as u128) as i32) };
        if r < 0 {
            return Err(DriverError::io("poll", std::io::Error::last_os_error()));
        }
        if r == 0 {
            return Ok(0);
        }
        self.file.read(buf).map_err(|e| DriverError::io(format!("read {}", self.path.display()), e))
    }
}

/// Records everything sent; used by packet tests and the mock backend.
#[derive(Default)]
pub struct MockHid {
    pub path: PathBuf,
    pub writes: Vec<Vec<u8>>,
    pub features: Vec<Vec<u8>>,
    /// Queued input reports returned by `read_timeout`.
    pub inputs: std::collections::VecDeque<Vec<u8>>,
}

impl MockHid {
    pub fn new() -> Self {
        MockHid { path: PathBuf::from("/mock/hidraw"), ..Default::default() }
    }
}

impl HidDevice for MockHid {
    fn path(&self) -> &Path {
        &self.path
    }
    fn write(&mut self, data: &[u8]) -> Result<usize, DriverError> {
        self.writes.push(data.to_vec());
        Ok(data.len())
    }
    fn send_feature(&mut self, data: &[u8]) -> Result<usize, DriverError> {
        self.features.push(data.to_vec());
        Ok(data.len())
    }
    fn get_feature(&mut self, buf: &mut [u8]) -> Result<usize, DriverError> {
        Ok(buf.len())
    }
    fn read_timeout(&mut self, buf: &mut [u8], _t: Duration) -> Result<usize, DriverError> {
        match self.inputs.pop_front() {
            Some(r) => {
                let n = r.len().min(buf.len());
                buf[..n].copy_from_slice(&r[..n]);
                Ok(n)
            }
            None => Ok(0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_parsing() {
        // Usage Page (Vendor 0xFF72), Usage (0xA1), Collection (Application)
        let d = [0x06, 0x72, 0xFF, 0x09, 0xA1, 0xA1, 0x01, 0xC0];
        assert_eq!(first_usage(&d), (Some(0xFF72), Some(0xA1)));
        // Generic desktop mouse
        let d = [0x05, 0x01, 0x09, 0x02, 0xA1, 0x01];
        assert_eq!(first_usage(&d), (Some(1), Some(2)));
    }

    #[test]
    fn ioctl_numbers_match_kernel() {
        // HIDIOCSFEATURE(65) and HIDIOCGFEATURE(65) from <linux/hidraw.h>
        assert_eq!(hidiocsfeature(65), 0xC041_4806);
        assert_eq!(hidiocgfeature(65), 0xC041_4807);
    }

    #[test]
    fn enumerate_fake_sysfs() {
        let t = tempfile::tempdir().unwrap();
        let usb = t.path().join("devices/usb1/1-2");
        let iface = usb.join("1-2:1.0");
        let hid = iface.join("0003:0B05:18F3.0001");
        fs::create_dir_all(&hid).unwrap();
        fs::write(iface.join("bInterfaceNumber"), "02\n").unwrap();
        fs::write(hid.join("uevent"), "HID_ID=0003:00000B05:000018F3\nHID_NAME=AsusTek AURA LED Controller\n").unwrap();
        fs::write(hid.join("report_descriptor"), [0x06, 0x72, 0xFF, 0xA1, 0x01]).unwrap();
        let class = t.path().join("class/hidraw/hidraw3");
        fs::create_dir_all(&class).unwrap();
        std::os::unix::fs::symlink(&hid, class.join("device")).unwrap();
        let list = enumerate(t.path(), Path::new("/dev"));
        assert_eq!(list.len(), 1);
        let h = &list[0];
        assert_eq!((h.vid, h.pid, h.interface, h.usage_page), (0x0B05, 0x18F3, Some(2), Some(0xFF72)));
        assert_eq!(h.path, Path::new("/dev/hidraw3"));
        assert_eq!(h.match_key(), "usb:0b05:18f3");
    }
}
