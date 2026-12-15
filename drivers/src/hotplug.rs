// SPDX-License-Identifier: GPL-2.0-or-later
//! Hot-plug: listen to kernel uevents (the same netlink stream udev uses)
//! for USB/hidraw devices appearing and disappearing.

use std::os::fd::{FromRawFd, OwnedFd};
use std::sync::mpsc::Sender;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UEvent {
    pub action: String,
    pub subsystem: String,
    pub devpath: String,
}

impl UEvent {
    /// Parse a kernel uevent datagram ("add@/devices/..\0ACTION=add\0...").
    pub fn parse(buf: &[u8]) -> Option<UEvent> {
        let mut action = None;
        let mut subsystem = None;
        let mut devpath = None;
        for part in buf.split(|b| *b == 0) {
            let s = std::str::from_utf8(part).ok()?;
            if let Some(v) = s.strip_prefix("ACTION=") {
                action = Some(v.to_string());
            } else if let Some(v) = s.strip_prefix("SUBSYSTEM=") {
                subsystem = Some(v.to_string());
            } else if let Some(v) = s.strip_prefix("DEVPATH=") {
                devpath = Some(v.to_string());
            }
        }
        Some(UEvent { action: action?, subsystem: subsystem?, devpath: devpath.unwrap_or_default() })
    }

    /// Events that can change the device list.
    pub fn is_relevant(&self) -> bool {
        matches!(self.subsystem.as_str(), "hidraw" | "usb" | "i2c-dev") && matches!(self.action.as_str(), "add" | "remove")
    }
}

/// Spawn a thread that forwards relevant uevents. Returns false if netlink
/// is unavailable (sandboxed environments); the app then offers "Rescan".
pub fn spawn(tx: Sender<UEvent>) -> bool {
    // SAFETY: plain socket syscalls; the fd is owned by OwnedFd below.
    let fd = unsafe { libc::socket(libc::AF_NETLINK, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, libc::NETLINK_KOBJECT_UEVENT) };
    if fd < 0 {
        return false;
    }
    let owned = unsafe { OwnedFd::from_raw_fd(fd) };
    let mut addr: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
    addr.nl_family = libc::AF_NETLINK as u16;
    addr.nl_groups = 1; // kernel events
    let r = unsafe { libc::bind(fd, &addr as *const _ as *const libc::sockaddr, std::mem::size_of::<libc::sockaddr_nl>() as u32) };
    if r < 0 {
        return false;
    }
    std::thread::Builder::new()
        .name("hotplug".into())
        .spawn(move || {
            use std::os::fd::AsRawFd;
            let mut buf = vec![0u8; 8192];
            loop {
                let n = unsafe { libc::recv(owned.as_raw_fd(), buf.as_mut_ptr() as *mut libc::c_void, buf.len(), 0) };
                if n <= 0 {
                    break;
                }
                if let Some(ev) = UEvent::parse(&buf[..n as usize]) {
                    if ev.is_relevant() && tx.send(ev).is_err() {
                        break;
                    }
                }
            }
        })
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_uevent() {
        let raw = b"add@/devices/pci0000:00/usb1/1-2\0ACTION=add\0DEVPATH=/devices/pci0000:00/usb1/1-2\0SUBSYSTEM=usb\0";
        let e = UEvent::parse(raw).unwrap();
        assert_eq!(e.action, "add");
        assert_eq!(e.subsystem, "usb");
        assert!(e.is_relevant());
        let e = UEvent::parse(b"change@/x\0ACTION=change\0SUBSYSTEM=power_supply\0").unwrap();
        assert!(!e.is_relevant());
        assert!(UEvent::parse(b"garbage").is_none());
    }
}
