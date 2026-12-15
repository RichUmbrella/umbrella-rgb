// SPDX-License-Identifier: GPL-3.0-or-later
//! Quiet UI sounds. Tones are synthesised once into small WAV files in the
//! runtime dir and played by the system player (pw-play, paplay or aplay), so
//! there is no audio library and a missing player just means silence.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

static ENABLED: AtomicBool = AtomicBool::new(true);

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

#[derive(Clone, Copy)]
pub enum Sfx {
    /// Lights on, effect or profile started: two soft rising notes.
    On,
    /// Effect stopped or lights off: one soft falling note.
    Off,
}

impl Sfx {
    fn name(self) -> &'static str {
        match self {
            Sfx::On => "on",
            Sfx::Off => "off",
        }
    }
    /// (frequency Hz, start s, length s) per note.
    fn notes(self) -> &'static [(f32, f32, f32)] {
        match self {
            Sfx::On => &[(880.0, 0.0, 0.09), (1318.5, 0.07, 0.14)],
            Sfx::Off => &[(784.0, 0.0, 0.08), (523.25, 0.06, 0.14)],
        }
    }
}

const RATE: u32 = 44100;

/// 16-bit mono WAV of soft sine notes with a fast attack and exponential decay.
pub fn wav(sfx: Sfx) -> Vec<u8> {
    let notes = sfx.notes();
    let len = notes.iter().map(|n| n.1 + n.2).fold(0.0, f32::max);
    let n = (len * RATE as f32) as usize;
    let mut pcm = Vec::with_capacity(n * 2);
    for i in 0..n {
        let t = i as f32 / RATE as f32;
        let mut v = 0.0;
        for &(f, start, dur) in notes {
            let u = t - start;
            if (0.0..dur).contains(&u) {
                let env = (u / 0.004).min(1.0) * (-u * 5.0 / dur).exp();
                v += (u * f * std::f32::consts::TAU).sin() * env;
            }
        }
        // Quiet on purpose: peak about -18 dBFS.
        pcm.extend_from_slice(&(((v * 0.12).clamp(-1.0, 1.0) * i16::MAX as f32) as i16).to_le_bytes());
    }
    let mut w = Vec::with_capacity(44 + pcm.len());
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes()); // PCM
    w.extend_from_slice(&1u16.to_le_bytes()); // mono
    w.extend_from_slice(&RATE.to_le_bytes());
    w.extend_from_slice(&(RATE * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
    w.extend_from_slice(&pcm);
    w
}

fn file(sfx: Sfx) -> Option<PathBuf> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let p = dir.join(format!("umbrella-rgb-{}.wav", sfx.name()));
    if !p.exists() {
        std::fs::write(&p, wav(sfx)).ok()?;
    }
    Some(p)
}

pub fn play(sfx: Sfx) {
    if !ENABLED.load(Ordering::Relaxed) {
        return;
    }
    std::thread::spawn(move || {
        let Some(p) = file(sfx) else { return };
        for player in ["pw-play", "paplay", "aplay"] {
            let mut cmd = Command::new(player);
            if player == "aplay" {
                cmd.arg("-q");
            }
            let ok = cmd.arg(&p).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
            if ok.is_ok_and(|s| s.success()) {
                return;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_is_valid_and_quiet() {
        let w = wav(Sfx::On);
        assert_eq!(&w[..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(w[4..8].try_into().unwrap()) as usize, w.len() - 8);
        let peak = w[44..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]).unsigned_abs()).max().unwrap();
        assert!(peak > 1000 && peak < 6000, "peak {peak}");
    }
}
