// SPDX-License-Identifier: GPL-2.0-or-later
//! Minimal usbfs access for vendor control transfers (Lian Li Uni Hub),
//! without libusb.

use crate::DriverError;
use std::fs::{self, File, OpenOptions};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

pub trait UsbControl: Send {
    fn control_out(&mut self, request: u8, value: u16, index: u16, data: &[u8]) -> Result<usize, DriverError>;
    fn control_in(&mut self, request: u8, value: u16, index: u16, buf: &mut [u8]) -> Result<usize, DriverError>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsbInfo {
    pub vid: u16,
    pub pid: u16,
    pub dev_path: PathBuf,
    pub sys_path: PathBuf,
    pub product: String,
}

/// List USB devices from `/sys/bus/usb/devices`.
pub fn enumerate(sysfs: &Path, dev: &Path) -> Vec<UsbInfo> {
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(sysfs.join("bus/usb/devices")) else { return out };
    for e in rd.flatten() {
        let p = e.path();
        let read = |n: &str| fs::read_to_string(p.join(n)).map(|s| s.trim().to_string()).ok();
        let (Some(v), Some(pr), Some(bus), Some(devnum)) = (read("idVendor"), read("idProduct"), read("busnum"), read("devnum")) else {
            continue;
        };
        let (Ok(vid), Ok(pid), Ok(bus), Ok(devnum)) =
            (u16::from_str_radix(&v, 16), u16::from_str_radix(&pr, 16), bus.parse::<u32>(), devnum.parse::<u32>())
        else {
            continue;
        };
        out.push(UsbInfo {
            vid,
            pid,
            dev_path: dev.join(format!("bus/usb/{bus:03}/{devnum:03}")),
            sys_path: p.clone(),
            product: read("product").unwrap_or_default(),
        });
    }
    out
}

#[repr(C)]
struct CtrlTransfer {
    b_request_type: u8,
    b_request: u8,
    w_value: u16,
    w_index: u16,
    w_length: u16,
    timeout: u32,
    data: *mut libc::c_void,
}

const fn usbdevfs_control() -> libc::c_ulong {
    // _IOWR('U', 0, struct usbdevfs_ctrltransfer)
    ((3u32 << 30) | ((std::mem::size_of::<CtrlTransfer>() as u32) << 16) | ((b'U' as u32) << 8)) as libc::c_ulong
}

pub struct LinuxUsb {
    file: File,
    path: PathBuf,
}

impl LinuxUsb {
    pub fn open(path: &Path) -> Result<Self, DriverError> {
        let file =
            OpenOptions::new().read(true).write(true).open(path).map_err(|e| DriverError::io(format!("open {}", path.display()), e))?;
        Ok(LinuxUsb { file, path: path.into() })
    }

    fn xfer(&mut self, rt: u8, req: u8, value: u16, index: u16, buf: *mut u8, len: usize) -> Result<usize, DriverError> {
        let mut c = CtrlTransfer {
            b_request_type: rt,
            b_request: req,
            w_value: value,
            w_index: index,
            w_length: len as u16,
            timeout: 1000,
            data: buf as *mut libc::c_void,
        };
        // SAFETY: c.data points to a buffer of w_length bytes valid for the call.
        let r = unsafe { libc::ioctl(self.file.as_raw_fd(), usbdevfs_control(), &mut c) };
        if r < 0 {
            return Err(DriverError::io(format!("control transfer {}", self.path.display()), std::io::Error::last_os_error()));
        }
        Ok(r as usize)
    }
}

impl UsbControl for LinuxUsb {
    fn control_out(&mut self, request: u8, value: u16, index: u16, data: &[u8]) -> Result<usize, DriverError> {
        let mut v = data.to_vec();
        self.xfer(0x40, request, value, index, v.as_mut_ptr(), v.len())
    }
    fn control_in(&mut self, request: u8, value: u16, index: u16, buf: &mut [u8]) -> Result<usize, DriverError> {
        let len = buf.len();
        self.xfer(0xC0, request, value, index, buf.as_mut_ptr(), len)
    }
}

/// Records control transfers for tests.
#[derive(Default)]
pub struct MockUsb {
    pub out: Vec<(u8, u16, u16, Vec<u8>)>,
}

impl UsbControl for MockUsb {
    fn control_out(&mut self, request: u8, value: u16, index: u16, data: &[u8]) -> Result<usize, DriverError> {
        self.out.push((request, value, index, data.to_vec()));
        Ok(data.len())
    }
    fn control_in(&mut self, _r: u8, _v: u16, _i: u16, buf: &mut [u8]) -> Result<usize, DriverError> {
        Ok(buf.len())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn ioctl_number() {
        // USBDEVFS_CONTROL on 64-bit Linux
        assert_eq!(super::usbdevfs_control(), 0xC018_5500);
    }
}
