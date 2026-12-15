// SPDX-License-Identifier: GPL-2.0-or-later
//! Colour types and conversions (RGB, HSV, hex).

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::str::FromStr;

/// An 8-bit-per-channel RGB colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const BLACK: Rgb = Rgb::new(0, 0, 0);
    pub const WHITE: Rgb = Rgb::new(255, 255, 255);
    pub const RED: Rgb = Rgb::new(255, 0, 0);
    pub const GREEN: Rgb = Rgb::new(0, 255, 0);
    pub const BLUE: Rgb = Rgb::new(0, 0, 255);

    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Rgb { r, g, b }
    }

    /// Build from a packed `0xRRGGBB` value.
    pub const fn from_u32(v: u32) -> Self {
        Rgb::new((v >> 16) as u8, (v >> 8) as u8, v as u8)
    }

    /// Pack as `0xRRGGBB`.
    pub const fn to_u32(self) -> u32 {
        ((self.r as u32) << 16) | ((self.g as u32) << 8) | self.b as u32
    }

    /// OpenRGB's `RGBColor` layout: `0x00BBGGRR`.
    pub const fn to_openrgb(self) -> u32 {
        ((self.b as u32) << 16) | ((self.g as u32) << 8) | self.r as u32
    }

    pub const fn from_openrgb(v: u32) -> Self {
        Rgb::new(v as u8, (v >> 8) as u8, (v >> 16) as u8)
    }

    /// Scale by a brightness factor in `0.0..=1.0`.
    pub fn scale(self, f: f32) -> Rgb {
        let f = f.clamp(0.0, 1.0);
        Rgb::new((self.r as f32 * f).round() as u8, (self.g as f32 * f).round() as u8, (self.b as f32 * f).round() as u8)
    }

    /// Linear interpolation between two colours, `t` in `0.0..=1.0`.
    pub fn lerp(self, other: Rgb, t: f32) -> Rgb {
        let t = t.clamp(0.0, 1.0);
        let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
        Rgb::new(mix(self.r, other.r), mix(self.g, other.g), mix(self.b, other.b))
    }

    /// Saturating add (used to blend effect layers).
    pub fn saturating_add(self, other: Rgb) -> Rgb {
        Rgb::new(self.r.saturating_add(other.r), self.g.saturating_add(other.g), self.b.saturating_add(other.b))
    }

    pub fn to_hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }

    pub fn to_hsv(self) -> Hsv {
        let r = self.r as f32 / 255.0;
        let g = self.g as f32 / 255.0;
        let b = self.b as f32 / 255.0;
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let d = max - min;
        let h = if d == 0.0 {
            0.0
        } else if max == r {
            60.0 * (((g - b) / d).rem_euclid(6.0))
        } else if max == g {
            60.0 * (((b - r) / d) + 2.0)
        } else {
            60.0 * (((r - g) / d) + 4.0)
        };
        let s = if max == 0.0 { 0.0 } else { d / max };
        Hsv { h, s, v: max }
    }
}

/// Hue in degrees `0..360`, saturation and value in `0..=1`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Hsv {
    pub h: f32,
    pub s: f32,
    pub v: f32,
}

impl Hsv {
    pub fn new(h: f32, s: f32, v: f32) -> Self {
        Hsv { h, s, v }
    }

    pub fn to_rgb(self) -> Rgb {
        let h = self.h.rem_euclid(360.0);
        let s = self.s.clamp(0.0, 1.0);
        let v = self.v.clamp(0.0, 1.0);
        let c = v * s;
        let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
        let m = v - c;
        let (r, g, b) = match (h / 60.0) as u32 {
            0 => (c, x, 0.0),
            1 => (x, c, 0.0),
            2 => (0.0, c, x),
            3 => (0.0, x, c),
            4 => (x, 0.0, c),
            _ => (c, 0.0, x),
        };
        let to8 = |f: f32| ((f + m) * 255.0).round().clamp(0.0, 255.0) as u8;
        Rgb::new(to8(r), to8(g), to8(b))
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("invalid colour '{0}': use #RRGGBB, RRGGBB or #RGB")]
pub struct ParseColorError(pub String);

impl FromStr for Rgb {
    type Err = ParseColorError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let t = s.trim().trim_start_matches('#').trim_start_matches("0x");
        let err = || ParseColorError(s.to_string());
        if !t.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(err());
        }
        match t.len() {
            6 => u32::from_str_radix(t, 16).map(Rgb::from_u32).map_err(|_| err()),
            3 => {
                let v = u32::from_str_radix(t, 16).map_err(|_| err())?;
                let e = |n: u32| ((n & 0xF) * 17) as u8;
                Ok(Rgb::new(e(v >> 8), e(v >> 4), e(v)))
            }
            _ => Err(err()),
        }
    }
}

impl fmt::Display for Rgb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl Serialize for Rgb {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for Rgb {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trip() {
        for s in ["#FF8000", "00ff7f", "#123456"] {
            let c: Rgb = s.parse().unwrap();
            assert_eq!(c.to_hex().to_lowercase(), format!("#{}", s.trim_start_matches('#').to_lowercase()));
        }
        assert_eq!("#F80".parse::<Rgb>().unwrap(), Rgb::new(0xFF, 0x88, 0x00));
        assert!("#GG0000".parse::<Rgb>().is_err());
        assert!("#12345".parse::<Rgb>().is_err());
    }

    #[test]
    fn hsv_primary_colours() {
        assert_eq!(Hsv::new(0.0, 1.0, 1.0).to_rgb(), Rgb::RED);
        assert_eq!(Hsv::new(120.0, 1.0, 1.0).to_rgb(), Rgb::GREEN);
        assert_eq!(Hsv::new(240.0, 1.0, 1.0).to_rgb(), Rgb::BLUE);
        assert_eq!(Hsv::new(360.0, 1.0, 1.0).to_rgb(), Rgb::RED);
        assert_eq!(Hsv::new(42.0, 0.0, 1.0).to_rgb(), Rgb::WHITE);
        assert_eq!(Hsv::new(42.0, 1.0, 0.0).to_rgb(), Rgb::BLACK);
    }

    #[test]
    fn rgb_hsv_round_trip_all_hues() {
        for r in (0..=255).step_by(15) {
            for g in (0..=255).step_by(15) {
                for b in (0..=255).step_by(15) {
                    let c = Rgb::new(r as u8, g as u8, b as u8);
                    assert_eq!(c.to_hsv().to_rgb(), c, "{c}");
                }
            }
        }
    }

    #[test]
    fn openrgb_packing() {
        let c = Rgb::new(0x11, 0x22, 0x33);
        assert_eq!(c.to_openrgb(), 0x00332211);
        assert_eq!(Rgb::from_openrgb(0x00332211), c);
        assert_eq!(c.to_u32(), 0x112233);
    }

    #[test]
    fn scale_and_lerp() {
        assert_eq!(Rgb::WHITE.scale(0.5), Rgb::new(128, 128, 128));
        assert_eq!(Rgb::BLACK.lerp(Rgb::WHITE, 1.0), Rgb::WHITE);
        assert_eq!(Rgb::RED.lerp(Rgb::BLUE, 0.5), Rgb::new(128, 0, 128));
    }
}
