// SPDX-License-Identifier: GPL-2.0-or-later
//! Generic I2C / SMBus layer.
//!
//! Safety model: a driver first gets an [`I2cProbe`], which can only issue
//! read transactions. Only [`I2cProbe::identified`] turns it into an
//! [`I2cDevice`] that can write, and that call requires a [`Identification`]
//! which can only be created by matching the device tables. A wrong write on
//! a GPU or RAM bus can brick firmware, so this split is deliberate.
//!
//! The Linux implementation follows the transaction types used by OpenRGB's
//! `i2c_smbus_linux.cpp` (raw I2C_RDWR for block transfers, I2C_SMBUS for
//! SMBus commands). Credit: OpenRGB project, GPL-2.0-or-later.

use crate::DriverError;
use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Raw bus operations. Implemented by the Linux `/dev/i2c-N` backend and by
/// the in-memory mock used in tests.
pub trait I2cBus: Send + Sync {
    fn name(&self) -> &str;
    fn path(&self) -> &Path;
    /// Plain I2C read of `buf.len()` bytes (no write phase). Read-only.
    fn i2c_read(&self, addr: u8, buf: &mut [u8]) -> Result<usize, DriverError>;
    /// SMBus "receive byte" (no command byte). Read-only.
    fn smbus_receive_byte(&self, addr: u8) -> Result<u8, DriverError>;
    /// Plain I2C write of `data` in one message.
    fn i2c_write(&self, addr: u8, data: &[u8]) -> Result<(), DriverError>;
    fn smbus_read_byte_data(&self, addr: u8, cmd: u8) -> Result<u8, DriverError>;
    fn smbus_write_byte_data(&self, addr: u8, cmd: u8, val: u8) -> Result<(), DriverError>;
    fn smbus_write_word_data(&self, addr: u8, cmd: u8, val: u16) -> Result<(), DriverError>;
    fn smbus_write_block_data(&self, addr: u8, cmd: u8, data: &[u8]) -> Result<(), DriverError>;
}

/// Proof that an address was positively identified from the device tables.
/// Fields are private so drivers cannot forge one.
#[derive(Clone, Debug)]
pub struct Identification {
    pub(crate) reason: String,
    _private: (),
}

impl Identification {
    pub(crate) fn new(reason: impl Into<String>) -> Self {
        Identification { reason: reason.into(), _private: () }
    }
    pub fn reason(&self) -> &str {
        &self.reason
    }
}

/// Read-only handle to one address on one bus.
#[derive(Clone)]
pub struct I2cProbe {
    bus: Arc<dyn I2cBus>,
    addr: u8,
}

impl I2cProbe {
    pub fn new(bus: Arc<dyn I2cBus>, addr: u8) -> Self {
        I2cProbe { bus, addr }
    }

    pub fn addr(&self) -> u8 {
        self.addr
    }

    pub fn bus(&self) -> &Arc<dyn I2cBus> {
        &self.bus
    }

    /// Does anything answer a read at this address?
    pub fn responds(&self) -> bool {
        let mut b = [0u8; 1];
        self.bus.i2c_read(self.addr, &mut b).is_ok() || self.bus.smbus_receive_byte(self.addr).is_ok()
    }

    pub fn read(&self, buf: &mut [u8]) -> Result<usize, DriverError> {
        self.bus.i2c_read(self.addr, buf)
    }

    /// Upgrade to a write-capable handle. Requires positive identification.
    pub fn identified(self, id: Identification) -> I2cDevice {
        log::info!("{} 0x{:02X}: identified ({})", self.bus.name(), self.addr, id.reason);
        I2cDevice { bus: self.bus, addr: self.addr, id }
    }
}

/// Write-capable handle for an identified device.
#[derive(Clone)]
pub struct I2cDevice {
    bus: Arc<dyn I2cBus>,
    addr: u8,
    id: Identification,
}

impl I2cDevice {
    pub fn addr(&self) -> u8 {
        self.addr
    }
    pub fn bus_name(&self) -> &str {
        self.bus.name()
    }
    pub fn bus_path(&self) -> &Path {
        self.bus.path()
    }
    pub fn identification(&self) -> &Identification {
        &self.id
    }
    pub fn write(&self, data: &[u8]) -> Result<(), DriverError> {
        self.bus.i2c_write(self.addr, data)
    }
    pub fn read(&self, buf: &mut [u8]) -> Result<usize, DriverError> {
        self.bus.i2c_read(self.addr, buf)
    }
    pub fn read_byte_data(&self, cmd: u8) -> Result<u8, DriverError> {
        self.bus.smbus_read_byte_data(self.addr, cmd)
    }
    pub fn write_byte_data(&self, cmd: u8, v: u8) -> Result<(), DriverError> {
        self.bus.smbus_write_byte_data(self.addr, cmd, v)
    }
    pub fn write_word_data(&self, cmd: u8, v: u16) -> Result<(), DriverError> {
        self.bus.smbus_write_word_data(self.addr, cmd, v)
    }
    pub fn write_block_data(&self, cmd: u8, d: &[u8]) -> Result<(), DriverError> {
        self.bus.smbus_write_block_data(self.addr, cmd, d)
    }
}

// ---------------------------------------------------------------------------
// Linux backend
// ---------------------------------------------------------------------------

const I2C_SLAVE: libc::c_ulong = 0x0703;
const I2C_RDWR: libc::c_ulong = 0x0707;
const I2C_SMBUS: libc::c_ulong = 0x0720;
const I2C_M_RD: u16 = 0x0001;
const I2C_SMBUS_READ: u8 = 1;
const I2C_SMBUS_WRITE: u8 = 0;
const I2C_SMBUS_BYTE: u32 = 1;
const I2C_SMBUS_BYTE_DATA: u32 = 2;
const I2C_SMBUS_WORD_DATA: u32 = 3;
const I2C_SMBUS_BLOCK_DATA: u32 = 5;

#[repr(C)]
struct I2cMsg {
    addr: u16,
    flags: u16,
    len: u16,
    buf: *mut u8,
}

#[repr(C)]
struct I2cRdwrData {
    msgs: *mut I2cMsg,
    nmsgs: u32,
}

#[repr(C)]
union I2cSmbusData {
    byte: u8,
    word: u16,
    block: [u8; 34],
}

#[repr(C)]
struct I2cSmbusIoctlData {
    read_write: u8,
    command: u8,
    size: u32,
    data: *mut I2cSmbusData,
}

/// A `/dev/i2c-N` adapter.
pub struct LinuxI2cBus {
    file: parking_lot::Mutex<File>,
    path: PathBuf,
    name: String,
}

impl LinuxI2cBus {
    pub fn open(path: &Path, name: &str) -> Result<Self, DriverError> {
        let file =
            OpenOptions::new().read(true).write(true).open(path).map_err(|e| DriverError::io(format!("open {}", path.display()), e))?;
        Ok(LinuxI2cBus { file: parking_lot::Mutex::new(file), path: path.into(), name: name.into() })
    }

    fn smbus(&self, addr: u8, rw: u8, cmd: u8, size: u32, data: &mut I2cSmbusData) -> Result<(), DriverError> {
        let f = self.file.lock();
        let fd = f.as_raw_fd();
        // SAFETY: valid fd, ioctl arguments match the kernel ABI.
        unsafe {
            if libc::ioctl(fd, I2C_SLAVE, addr as libc::c_ulong) < 0 {
                return Err(self.os_err("set address", addr));
            }
            let mut args = I2cSmbusIoctlData { read_write: rw, command: cmd, size, data };
            if libc::ioctl(fd, I2C_SMBUS, &mut args) < 0 {
                return Err(self.os_err("smbus transfer", addr));
            }
        }
        Ok(())
    }

    fn rdwr(&self, addr: u8, flags: u16, buf: &mut [u8]) -> Result<usize, DriverError> {
        if buf.len() > u16::MAX as usize {
            return Err(DriverError::Invalid("I2C message too long".into()));
        }
        let f = self.file.lock();
        let mut msg = I2cMsg { addr: addr as u16, flags, len: buf.len() as u16, buf: buf.as_mut_ptr() };
        let mut data = I2cRdwrData { msgs: &mut msg, nmsgs: 1 };
        // SAFETY: msg points into `buf`, which outlives the call.
        let r = unsafe { libc::ioctl(f.as_raw_fd(), I2C_RDWR, &mut data) };
        if r < 0 {
            return Err(self.os_err(if flags & I2C_M_RD != 0 { "read" } else { "write" }, addr));
        }
        Ok(msg.len as usize)
    }

    fn os_err(&self, what: &str, addr: u8) -> DriverError {
        DriverError::io(format!("{} {} at 0x{addr:02X}", self.path.display(), what), std::io::Error::last_os_error())
    }
}

impl I2cBus for LinuxI2cBus {
    fn name(&self) -> &str {
        &self.name
    }
    fn path(&self) -> &Path {
        &self.path
    }
    fn i2c_read(&self, addr: u8, buf: &mut [u8]) -> Result<usize, DriverError> {
        self.rdwr(addr, I2C_M_RD, buf)
    }
    fn smbus_receive_byte(&self, addr: u8) -> Result<u8, DriverError> {
        let mut d = I2cSmbusData { block: [0; 34] };
        self.smbus(addr, I2C_SMBUS_READ, 0, I2C_SMBUS_BYTE, &mut d)?;
        // SAFETY: kernel filled the byte field.
        Ok(unsafe { d.byte })
    }
    fn i2c_write(&self, addr: u8, data: &[u8]) -> Result<(), DriverError> {
        let mut v = data.to_vec();
        self.rdwr(addr, 0, &mut v).map(|_| ())
    }
    fn smbus_read_byte_data(&self, addr: u8, cmd: u8) -> Result<u8, DriverError> {
        let mut d = I2cSmbusData { block: [0; 34] };
        self.smbus(addr, I2C_SMBUS_READ, cmd, I2C_SMBUS_BYTE_DATA, &mut d)?;
        // SAFETY: kernel filled the byte field.
        Ok(unsafe { d.byte })
    }
    fn smbus_write_byte_data(&self, addr: u8, cmd: u8, val: u8) -> Result<(), DriverError> {
        let mut d = I2cSmbusData { byte: val };
        self.smbus(addr, I2C_SMBUS_WRITE, cmd, I2C_SMBUS_BYTE_DATA, &mut d)
    }
    fn smbus_write_word_data(&self, addr: u8, cmd: u8, val: u16) -> Result<(), DriverError> {
        let mut d = I2cSmbusData { word: val };
        self.smbus(addr, I2C_SMBUS_WRITE, cmd, I2C_SMBUS_WORD_DATA, &mut d)
    }
    fn smbus_write_block_data(&self, addr: u8, cmd: u8, data: &[u8]) -> Result<(), DriverError> {
        if data.len() > 32 {
            return Err(DriverError::Invalid("SMBus block longer than 32 bytes".into()));
        }
        let mut block = [0u8; 34];
        block[0] = data.len() as u8;
        block[1..=data.len()].copy_from_slice(data);
        let mut d = I2cSmbusData { block };
        self.smbus(addr, I2C_SMBUS_WRITE, cmd, I2C_SMBUS_BLOCK_DATA, &mut d)
    }
}

// ---------------------------------------------------------------------------
// Mock bus for tests and `--mock`
// ---------------------------------------------------------------------------

/// One recorded transaction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum I2cOp {
    Read { addr: u8, len: usize },
    ReceiveByte { addr: u8 },
    Write { addr: u8, data: Vec<u8> },
    ReadByteData { addr: u8, cmd: u8 },
    WriteByteData { addr: u8, cmd: u8, val: u8 },
    WriteWordData { addr: u8, cmd: u8, val: u16 },
    WriteBlockData { addr: u8, cmd: u8, data: Vec<u8> },
}

impl I2cOp {
    pub fn is_write(&self) -> bool {
        matches!(self, I2cOp::Write { .. } | I2cOp::WriteByteData { .. } | I2cOp::WriteWordData { .. } | I2cOp::WriteBlockData { .. })
    }
    pub fn addr(&self) -> u8 {
        match *self {
            I2cOp::Read { addr, .. }
            | I2cOp::ReceiveByte { addr }
            | I2cOp::Write { addr, .. }
            | I2cOp::ReadByteData { addr, .. }
            | I2cOp::WriteByteData { addr, .. }
            | I2cOp::WriteWordData { addr, .. }
            | I2cOp::WriteBlockData { addr, .. } => addr,
        }
    }
}

type Responder = Box<dyn Fn(u8, &[u8]) -> Option<Vec<u8>> + Send + Sync>;

/// In-memory bus. Addresses in `present` ACK; reads are answered by the
/// responder, which sees the last bytes written to that address.
pub struct MockI2cBus {
    name: String,
    path: PathBuf,
    present: Vec<u8>,
    log: parking_lot::Mutex<Vec<I2cOp>>,
    last_write: parking_lot::Mutex<std::collections::HashMap<u8, Vec<u8>>>,
    responder: Responder,
    // Like the RX 9070 controller: reads NAK until something was written.
    quiet_until_written: bool,
}

impl MockI2cBus {
    pub fn new(name: &str, present: &[u8]) -> Self {
        MockI2cBus {
            name: name.into(),
            path: PathBuf::from(format!("/mock/{name}")),
            present: present.to_vec(),
            log: Default::default(),
            last_write: Default::default(),
            responder: Box::new(|_, _| None),
            quiet_until_written: false,
        }
    }

    pub fn quiet_until_written(mut self) -> Self {
        self.quiet_until_written = true;
        self
    }

    pub fn with_responder(mut self, f: impl Fn(u8, &[u8]) -> Option<Vec<u8>> + Send + Sync + 'static) -> Self {
        self.responder = Box::new(f);
        self
    }

    pub fn ops(&self) -> Vec<I2cOp> {
        self.log.lock().clone()
    }

    pub fn writes(&self) -> Vec<I2cOp> {
        self.ops().into_iter().filter(I2cOp::is_write).collect()
    }

    pub fn clear(&self) {
        self.log.lock().clear();
    }

    fn check_read(&self, addr: u8) -> Result<(), DriverError> {
        self.check(addr)?;
        if self.quiet_until_written && !self.last_write.lock().contains_key(&addr) {
            return Err(DriverError::io(format!("mock 0x{addr:02X}"), std::io::Error::from_raw_os_error(libc::ENXIO)));
        }
        Ok(())
    }

    fn check(&self, addr: u8) -> Result<(), DriverError> {
        if self.present.contains(&addr) {
            Ok(())
        } else {
            Err(DriverError::io(format!("mock 0x{addr:02X}"), std::io::Error::from_raw_os_error(libc::ENXIO)))
        }
    }

    fn record(&self, op: I2cOp) {
        self.log.lock().push(op);
    }
}

impl I2cBus for MockI2cBus {
    fn name(&self) -> &str {
        &self.name
    }
    fn path(&self) -> &Path {
        &self.path
    }
    fn i2c_read(&self, addr: u8, buf: &mut [u8]) -> Result<usize, DriverError> {
        self.record(I2cOp::Read { addr, len: buf.len() });
        self.check_read(addr)?;
        let last = self.last_write.lock().get(&addr).cloned().unwrap_or_default();
        let resp = (self.responder)(addr, &last).unwrap_or_default();
        let n = resp.len().min(buf.len());
        buf[..n].copy_from_slice(&resp[..n]);
        buf[n..].iter_mut().for_each(|b| *b = 0);
        Ok(buf.len())
    }
    fn smbus_receive_byte(&self, addr: u8) -> Result<u8, DriverError> {
        self.record(I2cOp::ReceiveByte { addr });
        self.check_read(addr)?;
        Ok(0)
    }
    fn i2c_write(&self, addr: u8, data: &[u8]) -> Result<(), DriverError> {
        self.record(I2cOp::Write { addr, data: data.to_vec() });
        self.check(addr)?;
        self.last_write.lock().insert(addr, data.to_vec());
        Ok(())
    }
    fn smbus_read_byte_data(&self, addr: u8, cmd: u8) -> Result<u8, DriverError> {
        self.record(I2cOp::ReadByteData { addr, cmd });
        self.check(addr)?;
        Ok((self.responder)(addr, &[cmd]).and_then(|v| v.first().copied()).unwrap_or(0))
    }
    fn smbus_write_byte_data(&self, addr: u8, cmd: u8, val: u8) -> Result<(), DriverError> {
        self.record(I2cOp::WriteByteData { addr, cmd, val });
        self.check(addr)
    }
    fn smbus_write_word_data(&self, addr: u8, cmd: u8, val: u16) -> Result<(), DriverError> {
        self.record(I2cOp::WriteWordData { addr, cmd, val });
        self.check(addr)
    }
    fn smbus_write_block_data(&self, addr: u8, cmd: u8, data: &[u8]) -> Result<(), DriverError> {
        self.record(I2cOp::WriteBlockData { addr, cmd, data: data.to_vec() });
        self.check(addr)
    }
}

/// Read-only register dump for the debug screen: plain I2C reads of growing
/// length, no write phase at all. (An SMBus "read byte data" would first
/// write a command byte, and on command-based controllers like Fusion 2 a
/// single written byte such as 0xAA means "save to flash".)
pub fn readonly_dump(probe: &I2cProbe) -> String {
    let mut out = format!("{} address 0x{:02X} (read-only)\n", probe.bus().name(), probe.addr());
    for len in [4usize, 8, 16, 32, 64] {
        let mut buf = vec![0u8; len];
        match probe.read(&mut buf) {
            Ok(n) => {
                let hex: Vec<String> = buf[..n].iter().map(|b| format!("{b:02X}")).collect();
                out.push_str(&format!("  read {len:>2}: {}\n", hex.join(" ")));
            }
            Err(e) => out.push_str(&format!("  read {len:>2}: error: {e}\n")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_only_reads() {
        let bus = Arc::new(MockI2cBus::new("bus", &[0x73]));
        let p = I2cProbe::new(bus.clone(), 0x73);
        assert!(p.responds());
        assert!(!I2cProbe::new(bus.clone(), 0x50).responds());
        let _ = readonly_dump(&p);
        assert!(bus.writes().is_empty(), "probe must never write: {:?}", bus.ops());
    }

    #[test]
    fn device_writes_after_identification() {
        let bus = Arc::new(MockI2cBus::new("bus", &[0x73]));
        let d = I2cProbe::new(bus.clone(), 0x73).identified(Identification::new("test"));
        d.write(&[1, 2, 3]).unwrap();
        assert_eq!(bus.writes(), vec![I2cOp::Write { addr: 0x73, data: vec![1, 2, 3] }]);
    }
}
