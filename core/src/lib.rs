// SPDX-License-Identifier: GPL-2.0-or-later
//! Umbrella RGB core: device model, colour maths, effects engine, presets,
//! profiles and configuration storage. Contains no UI or hardware code.

pub mod color;
pub mod config;
pub mod device;
pub mod effects;
pub mod profile;

pub use color::{Hsv, Rgb};
pub use device::{ColorMode, DeviceInfo, DeviceState, DeviceType, Led, Mode, Zone, ZoneType};
pub use effects::{Canvas, Direction, EffectConfig, EffectKind};
pub use profile::{builtin_presets, Look, Preset, Profile};
