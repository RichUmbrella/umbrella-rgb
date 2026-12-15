// SPDX-License-Identifier: GPL-2.0-or-later
//! Mock device backend (`--mock`): a full set of virtual devices so the UI can
//! be run and tested with no RGB hardware. The graphics card runs the real
//! Fusion 2 Blackwell driver against an in-memory I2C bus.

use crate::controllers::fusion2_blackwell::{self, Fusion2Blackwell, Layout};
use crate::i2c::{I2cBus, I2cProbe, Identification, MockI2cBus};
use crate::{fit_colors, mode_of, DriverError, RgbController};
use std::sync::Arc;
use umbrella_core::{DeviceInfo, DeviceState, DeviceType, Mode, Rgb, Zone};

/// A purely virtual device that remembers what it was told.
pub struct MockDevice {
    info: DeviceInfo,
    state: Option<DeviceState>,
    pub frames: u64,
    pub fail_writes: bool,
}

impl MockDevice {
    pub fn new(info: DeviceInfo) -> Self {
        MockDevice { info, state: None, frames: 0, fail_writes: false }
    }
}

impl RgbController for MockDevice {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }
    fn read_state(&mut self) -> Option<DeviceState> {
        self.state.clone()
    }
    fn apply(&mut self, s: &DeviceState) -> Result<(), DriverError> {
        if self.fail_writes {
            return Err(DriverError::Protocol("simulated write failure".into()));
        }
        let _ = mode_of(&self.info, s);
        self.state = Some(s.clone());
        Ok(())
    }
    fn set_leds(&mut self, colors: &[Rgb]) -> Result<(), DriverError> {
        if self.fail_writes {
            return Err(DriverError::Protocol("simulated write failure".into()));
        }
        self.frames += 1;
        let mut s = self.state.clone().unwrap_or_else(|| self.info.default_state());
        s.colors = fit_colors(colors, self.info.led_count());
        self.state = Some(s);
        Ok(())
    }
    fn save_to_device(&mut self) -> Result<(), DriverError> {
        Ok(())
    }
    fn supports_save(&self) -> bool {
        true
    }
}

#[allow(clippy::too_many_arguments)]
fn info(id: &str, name: &str, vendor: &str, kind: DeviceType, zones: Vec<Zone>, modes: Vec<Mode>, x: f32, y: f32) -> DeviceInfo {
    DeviceInfo {
        id: format!("mock:{id}"),
        name: name.into(),
        vendor: vendor.into(),
        kind,
        location: "Mock device".into(),
        driver: "Mock".into(),
        match_key: Some(format!("mock:{id}")),
        zones,
        modes,
        physical_x: x,
        physical_y: y,
        min_write_interval_ms: 0,
    }
}

fn std_modes() -> Vec<Mode> {
    vec![
        Mode::simple("Direct", 0).per_led().direct(),
        Mode::simple("Static", 1).per_led().brightness(0, 100).savable(),
        Mode::simple("Breathing", 2).per_led().speed(0, 100).brightness(0, 100).savable(),
        Mode::simple("Colour cycle", 3).speed(0, 100).brightness(0, 100).savable(),
        Mode::simple("Off", 4),
    ]
}

/// The graphics card: real Blackwell driver, mock bus that answers like an
/// RX 9070 XT does in OpenRGB's notes (01 02 01 00).
pub fn mock_gpu() -> Box<dyn RgbController> {
    let bus = Arc::new(
        MockI2cBus::new("Mock AMDGPU DM i2c OEM bus", &[0x75])
            .with_responder(|_, last| (last.first() == Some(&fusion2_blackwell::CMD_IDENTIFY)).then(|| vec![0x01, 0x02, 0x01, 0x00])),
    );
    let probe = I2cProbe::new(bus as Arc<dyn I2cBus>, 0x75);
    let dev = probe.clone().identified(Identification::new("mock backend"));
    let mut i = fusion2_blackwell::build_info(
        "mock:gpu".into(),
        "Gigabyte Radeon RX 9070 GRE GAMING OC 12G (mock)",
        "Mock I2C 0x75".into(),
        Some("mock:gpu".into()),
        Layout::Gaming,
    );
    i.min_write_interval_ms = 0;
    match Fusion2Blackwell::open(i.clone(), Layout::Gaming, dev, probe) {
        Ok(Some(c)) => Box::new(c),
        _ => Box::new(MockDevice::new(i)),
    }
}

pub fn devices() -> Vec<Box<dyn RgbController>> {
    devices_with(&[])
}

/// Mock devices; the motherboard is a real Fusion 2 driver on a no-op HID
/// stub, so slot roles and the LED finder work in --mock.
pub fn devices_with(roles: &[umbrella_core::config::SlotRole]) -> Vec<Box<dyn RgbController>> {
    let mut v: Vec<Box<dyn RgbController>> = vec![mock_gpu()];
    for slot in 0..2 {
        v.push(Box::new(MockDevice::new(info(
            &format!("ram{slot}"),
            &format!("Memory stick {}", slot + 1),
            "G.Skill",
            DeviceType::Dram,
            vec![Zone::linear("DRAM", 8, 0.5)],
            std_modes(),
            0.62 + 0.04 * slot as f32,
            0.25,
        ))));
    }
    // Discards packets (MockHid would keep every frame of a running effect).
    struct NullHid(std::path::PathBuf);
    impl crate::hid::HidDevice for NullHid {
        fn path(&self) -> &std::path::Path {
            &self.0
        }
        fn write(&mut self, d: &[u8]) -> Result<usize, crate::DriverError> {
            Ok(d.len())
        }
        fn send_feature(&mut self, d: &[u8]) -> Result<usize, crate::DriverError> {
            Ok(d.len())
        }
        fn get_feature(&mut self, b: &mut [u8]) -> Result<usize, crate::DriverError> {
            Ok(b.len())
        }
        fn read_timeout(&mut self, _b: &mut [u8], _t: std::time::Duration) -> Result<usize, crate::DriverError> {
            Ok(0)
        }
    }
    let hid = NullHid("/mock/hidraw-fusion2".into());
    if let Ok(views) =
        crate::controllers::fusion2_usb::Fusion2Usb::open(Box::new(hid), "mock:mb".into(), "Motherboard", 0x5702, "mock:fusion2".into())
            .and_then(|c| c.split(roles))
    {
        v.extend(views.into_iter().map(|c| Box::new(c) as Box<dyn RgbController>));
    }
    for f in 0..3 {
        v.push(Box::new(MockDevice::new(info(
            &format!("fan{f}"),
            &format!("Front fan {}", f + 1),
            "Lian Li",
            DeviceType::Fan,
            vec![Zone::ring("Ring", 12, 0.5, 0.5, 0.4)],
            std_modes(),
            0.92,
            0.2 + 0.3 * f as f32,
        ))));
    }
    let kb_leds: Vec<_> = (0..6)
        .flat_map(|r| {
            (0..18).map(move |c| umbrella_core::Led {
                name: format!("Key {},{}", r + 1, c + 1),
                x: (c as f32 + 0.5) / 18.0,
                y: (r as f32 + 0.5) / 6.0,
            })
        })
        .collect();
    v.push(Box::new(MockDevice::new(info(
        "kb",
        "Keyboard",
        "Razer",
        DeviceType::Keyboard,
        vec![Zone { name: "Keys".into(), kind: umbrella_core::ZoneType::Matrix, leds: kb_leds }],
        std_modes(),
        0.5,
        0.95,
    ))));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mock_backend_has_working_devices() {
        let mut d = devices();
        assert!(d.len() >= 7);
        assert_eq!(d[0].info().driver, "Gigabyte RGB Fusion 2 GPU (Blackwell-style)");
        for dev in d.iter_mut() {
            let s = dev.info().default_state();
            dev.apply(&s).unwrap();
            dev.set_leds(&[Rgb::RED]).unwrap();
        }
    }
}
