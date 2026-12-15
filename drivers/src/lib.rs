// SPDX-License-Identifier: GPL-2.0-or-later
//! Native RGB controller drivers.
//!
//! Every controller family implements [`RgbController`]. Protocols marked
//! "ported from OpenRGB" follow the OpenRGB project's reverse-engineered
//! drivers (https://gitlab.com/CalcProgrammer1/OpenRGB, GPL-2.0-or-later);
//! their packet tests compare against bytes produced by OpenRGB's own code.

pub mod controllers;
pub mod detect;
pub mod hid;
pub mod hotplug;
pub mod i2c;
pub mod mock;
pub mod pci;
pub mod tables;
pub mod throttle;
pub mod unknown;
pub mod usb;

use umbrella_core::{DeviceInfo, DeviceState, Rgb};

pub use detect::{detect, DetectOptions, DetectReport};
pub use tables::DeviceTables;
pub use throttle::Throttle;

/// Controller names that may appear in device tables.
pub const KNOWN_CONTROLLERS: &[&str] = &[
    "fusion2_gpu",
    "fusion2_blackwell_gpu",
    "aura_usb_mainboard",
    "aura_usb_addressable",
    "fusion2_usb",
    "msi_mystic_light",
    "corsair_lighting_node",
    "razer",
    "logitech_hidpp",
    "steelseries_rival3",
    "nzxt_hue2",
    "lianli_unihub",
    "ene_dram",
    "corsair_vengeance",
    "kingston_fury",
];

#[derive(Debug, thiserror::Error)]
pub enum DriverError {
    #[error("{context}: {source}")]
    Io { context: String, source: std::io::Error },
    #[error("no permission to access {0}. Run the first-time setup to install the access rules.")]
    Permission(String),
    #[error("this device does not support that")]
    Unsupported,
    #[error("{0}")]
    Invalid(String),
    #[error("the device did not answer as expected: {0}")]
    Protocol(String),
    #[error("the device was disconnected")]
    Disconnected,
}

impl DriverError {
    pub fn io(context: impl Into<String>, e: std::io::Error) -> Self {
        let context = context.into();
        match e.kind() {
            std::io::ErrorKind::PermissionDenied => DriverError::Permission(context),
            _ if e.raw_os_error() == Some(libc::ENODEV) => DriverError::Disconnected,
            _ => DriverError::Io { context, source: e },
        }
    }

    pub fn is_permission(&self) -> bool {
        matches!(self, DriverError::Permission(_))
    }
}

/// One RGB controller (a device). Drivers keep the hardware protocol behind
/// this trait; the app only deals in [`DeviceState`]s and colour arrays.
pub trait RgbController: Send {
    fn info(&self) -> &DeviceInfo;

    /// Read the current state back from the hardware, if the protocol allows.
    fn read_state(&mut self) -> Option<DeviceState> {
        None
    }

    /// Set mode, speed, brightness and colours.
    fn apply(&mut self, state: &DeviceState) -> Result<(), DriverError>;

    /// Fast path for software effects: per-LED colours in the direct mode.
    /// Drivers that need a mode switch first do it on the first call.
    fn set_leds(&mut self, colors: &[Rgb]) -> Result<(), DriverError>;

    /// Store the current look in the device so it stays after the app closes.
    fn save_to_device(&mut self) -> Result<(), DriverError> {
        Err(DriverError::Unsupported)
    }

    fn supports_save(&self) -> bool {
        false
    }

    /// Text for the debug screen (read-only register dump, protocol notes).
    fn debug_info(&mut self) -> Option<String> {
        None
    }

    /// Send anything a driver deferred to respect the hardware's pacing.
    /// Called every effects-thread tick.
    fn flush(&mut self) -> Result<(), DriverError> {
        Ok(())
    }

    /// LED finder: the physical controller's key and its number of lighting slots.
    /// Several devices (board + fan views) can share one controller.
    fn finder(&self) -> Option<(String, usize)> {
        None
    }

    /// LED finder: light only `slot` (0-based) in `c`, every other slot dark.
    fn finder_show(&mut self, _slot: Option<usize>, _c: Rgb) -> Result<(), DriverError> {
        Err(DriverError::Unsupported)
    }
}

/// Common helper: resolve a state's mode, clamped to the device's list.
pub(crate) fn mode_of<'a>(info: &'a DeviceInfo, s: &DeviceState) -> &'a umbrella_core::Mode {
    &info.modes[s.mode.min(info.modes.len().saturating_sub(1))]
}

/// Common helper: colours for `n` LEDs, padding with the last colour.
pub(crate) fn fit_colors(colors: &[Rgb], n: usize) -> Vec<Rgb> {
    let fill = colors.last().copied().unwrap_or(Rgb::BLACK);
    (0..n).map(|i| colors.get(i).copied().unwrap_or(fill)).collect()
}
