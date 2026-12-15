// SPDX-License-Identifier: GPL-2.0-or-later
//! One module per controller family.

pub mod aura_usb;
pub mod corsair_lighting_node;
pub mod fusion2_blackwell;
pub mod fusion2_gpu;
pub mod fusion2_usb;
pub mod lianli;
pub mod logitech;
pub mod msi_mystic_light;
pub mod nzxt_hue2;
pub mod razer;
pub mod smbus_ram;
pub mod steelseries;

#[cfg(test)]
pub(crate) mod testutil;
