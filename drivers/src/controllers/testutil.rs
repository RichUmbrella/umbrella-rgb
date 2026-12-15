// SPDX-License-Identifier: GPL-2.0-or-later
//! Helpers for comparing packets with the OpenRGB reference recordings in
//! `drivers/tests/reference/*.txt`.

/// Reference file → lines (section headers kept, licence header dropped).
pub fn reference_blocks(src: &str) -> Vec<String> {
    src.lines()
        .filter(|l| !l.starts_with("# Generated") && !l.starts_with("# recording"))
        .map(|l| l.trim_end().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

/// Only the lines of the named sections (and their headers).
pub fn reference_sections(src: &str, names: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    let mut keep = false;
    for l in reference_blocks(src) {
        if let Some(title) = l.strip_prefix("# ") {
            keep = names.contains(&title);
        }
        if keep {
            out.push(l);
        }
    }
    out
}

/// Builds lines in the same format as the reference stubs.
#[derive(Default)]
pub struct Recorder {
    lines: Vec<String>,
}

impl Recorder {
    pub fn section(&mut self, title: &str) {
        self.lines.push(format!("# {title}"));
    }

    pub fn raw(&mut self, kind: &str, addr: u8, data: &[u8]) {
        let mut s = format!("{kind} {addr:02X}");
        for b in data {
            s.push_str(&format!(" {b:02X}"));
        }
        self.lines.push(s);
    }

    pub fn i2c<const N: usize>(&mut self, addr: u8, pkts: &[[u8; N]]) {
        for p in pkts {
            self.raw("I2CW", addr, p);
        }
    }

    pub fn hid_writes(&mut self, w: &[Vec<u8>]) {
        for p in w {
            self.raw("HIDW", 0, p);
        }
    }

    pub fn hid_features(&mut self, w: &[Vec<u8>]) {
        for p in w {
            self.raw("HIDF", 0, p);
        }
    }

    pub fn blocks(&self) -> Vec<String> {
        self.lines.clone()
    }
}
