// SPDX-License-Identifier: GPL-2.0-or-later
//! Reactive lighting: audio visualiser (PipeWire), screen ambient (XDG
//! ScreenCast portal) and temperature colours (hwmon).

use parking_lot::Mutex;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use umbrella_core::config::TemperatureConfig;
use umbrella_core::{Canvas, Hsv, Rgb};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioStyle {
    Spectrum,
    BeatPulse,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenStyle {
    Average,
    Edges,
}

pub const BANDS: usize = 16;

#[derive(Default)]
pub struct AudioData {
    bands: [f32; BANDS],
    beat: f32,
    status: String,
}

#[derive(Default)]
pub struct ScreenData {
    /// 16 × 9 RGB thumbnail of the screen.
    pixels: Vec<Rgb>,
    status: String,
}

pub enum Source {
    Audio { style: AudioStyle, color: Rgb, data: Arc<Mutex<AudioData>> },
    Screen { style: ScreenStyle, data: Arc<Mutex<ScreenData>> },
    Temperature { cfg: TemperatureConfig, current: Arc<Mutex<Option<f32>>> },
}

/// A running reactive mode. Dropping it stops its worker.
pub struct Reactive {
    pub source: Source,
    stop: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
}

impl Drop for Reactive {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        reap(&self.child);
    }
}

impl Reactive {
    pub fn status(&self) -> String {
        match &self.source {
            Source::Audio { data, .. } => data.lock().status.clone(),
            Source::Screen { data, .. } => data.lock().status.clone(),
            Source::Temperature { cfg, current } => match *current.lock() {
                Some(t) => format!("{}: {t:.0} °C", cfg.sensor),
                None => format!("Waiting for sensor {}", cfg.sensor),
            },
        }
    }

    /// Short name for status indicators.
    pub fn label(&self) -> &'static str {
        match &self.source {
            Source::Audio { style: AudioStyle::Spectrum, .. } => "Music spectrum",
            Source::Audio { .. } => "Music beat",
            Source::Screen { style: ScreenStyle::Average, .. } => "Screen average",
            Source::Screen { .. } => "Screen edges",
            Source::Temperature { .. } => "Temperature",
        }
    }

    /// Live input level 0..1 for the status meter.
    pub fn level(&self) -> f32 {
        match &self.source {
            Source::Audio { data, .. } => {
                let d = data.lock();
                d.bands.iter().copied().fold(d.beat, f32::max)
            }
            Source::Screen { data, .. } => {
                let a = average(&data.lock().pixels);
                a.r.max(a.g).max(a.b) as f32 / 255.0
            }
            Source::Temperature { .. } => 1.0,
        }
    }

    pub fn render(&self, canvas: &Canvas, _t: f64, out: &mut [Vec<Rgb>]) {
        match &self.source {
            Source::Audio { style, color, data } => {
                let d = data.lock();
                for (dev, buf) in canvas.devices.iter().zip(out.iter_mut()) {
                    buf.clear();
                    buf.extend(dev.iter().map(|&(x, y, _)| match style {
                        AudioStyle::Spectrum => {
                            let band = ((x * BANDS as f32) as usize).min(BANDS - 1);
                            let level = d.bands[band].clamp(0.0, 1.0);
                            // Bars grow from the bottom; hue follows frequency.
                            // Full colour inside the bar; elsewhere a glow that follows the band,
                            // so single-LED devices high on the canvas still react.
                            let v = if 1.0 - y <= level { 1.0 } else { 0.08 + 0.92 * level };
                            Hsv::new(240.0 - 240.0 * x, 1.0, v).to_rgb()
                        }
                        // A faint base so the lights never look switched off between beats.
                        AudioStyle::BeatPulse => color.scale(0.12 + 0.88 * d.beat),
                    }));
                }
            }
            Source::Screen { style, data } => {
                let d = data.lock();
                let avg = average(&d.pixels);
                for (dev, buf) in canvas.devices.iter().zip(out.iter_mut()) {
                    buf.clear();
                    buf.extend(dev.iter().map(|&(x, y, _)| match style {
                        ScreenStyle::Average => avg,
                        ScreenStyle::Edges => edge_color(&d.pixels, x, y),
                    }));
                }
            }
            Source::Temperature { cfg, current } => {
                let c = current.lock().map(|t| temperature_color(cfg, t)).unwrap_or(cfg.cold);
                for (dev, buf) in canvas.devices.iter().zip(out.iter_mut()) {
                    buf.clear();
                    buf.resize(dev.len(), c);
                }
            }
        }
    }

    // ------------------------------------------------------------------

    pub fn audio(style: AudioStyle, color: Rgb, gain: f32) -> Reactive {
        let data = Arc::new(Mutex::new(AudioData { status: "Starting audio capture…".into(), ..Default::default() }));
        let stop = Arc::new(AtomicBool::new(false));
        let child = Arc::new(Mutex::new(None));
        let (d2, s2, c2) = (data.clone(), stop.clone(), child.clone());
        std::thread::spawn(move || {
            // The recorder exits when the sound server restarts: start it again.
            while !s2.load(Ordering::Relaxed) {
                audio_worker(&d2, &s2, &c2, gain);
                reap(&c2);
                std::thread::sleep(Duration::from_secs(2));
            }
        });
        Reactive { source: Source::Audio { style, color, data }, stop, child }
    }

    pub fn temperature(cfg: TemperatureConfig) -> Reactive {
        let current = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        let (c2, s2, sensor) = (current.clone(), stop.clone(), cfg.sensor.clone());
        std::thread::spawn(move || {
            while !s2.load(Ordering::Relaxed) {
                *c2.lock() = read_sensor(&sensor);
                std::thread::sleep(Duration::from_secs(1));
            }
        });
        Reactive { source: Source::Temperature { cfg, current }, stop, child: Arc::new(Mutex::new(None)) }
    }

    pub fn screen(style: ScreenStyle) -> Reactive {
        let data = Arc::new(Mutex::new(ScreenData { status: "Asking for screen access…".into(), ..Default::default() }));
        let stop = Arc::new(AtomicBool::new(false));
        let child = Arc::new(Mutex::new(None));
        let (d2, s2, c2) = (data.clone(), stop.clone(), child.clone());
        std::thread::spawn(move || {
            if let Err(e) = screen_worker(&d2, &s2, &c2) {
                d2.lock().status = e;
            }
            reap(&c2);
        });
        Reactive { source: Source::Screen { style, data }, stop, child }
    }
}

/// Stop the capture program. Workers call this at their end: one that was
/// still starting when the mode was dropped would otherwise run forever.
fn reap(child: &Mutex<Option<Child>>) {
    if let Some(mut c) = child.lock().take() {
        let _ = c.kill();
        let _ = c.wait();
    }
}

// ---------------- audio ----------------

fn spawn_capture() -> Option<Child> {
    // PipeWire: capture what is playing (the default sink's monitor).
    // --raw: without it pw-record writes a Sun .snd header and big-endian samples.
    let pw = Command::new("pw-record")
        .args(["--raw", "--rate", "16000", "--channels", "1", "--format", "f32", "-P", "{ stream.capture.sink = true }", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    if let Ok(mut c) = pw {
        // Older pw-record has no --raw and exits at once; then try parec.
        std::thread::sleep(std::time::Duration::from_millis(300));
        if matches!(c.try_wait(), Ok(None)) {
            return Some(c);
        }
    }
    // PulseAudio / pipewire-pulse fallback.
    Command::new("parec")
        .args(["-d", "@DEFAULT_MONITOR@", "--rate=16000", "--channels=1", "--format=float32le", "--raw"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()
}

fn audio_worker(data: &Mutex<AudioData>, stop: &AtomicBool, child: &Mutex<Option<Child>>, gain: f32) {
    let Some(mut c) = spawn_capture() else {
        data.lock().status = "Audio capture needs PipeWire (pw-record) or PulseAudio (parec).".into();
        return;
    };
    let mut out = c.stdout.take().expect("piped stdout");
    *child.lock() = Some(c);
    data.lock().status = "Listening to system audio".into();
    const N: usize = 512;
    let mut raw = vec![0u8; N * 4];
    let mut avg_energy = 0.01f32;
    let mut beat = 0.0f32;
    let mut smooth = [0.0f32; BANDS];
    let mut peak = 0.0f32;
    while !stop.load(Ordering::Relaxed) {
        if out.read_exact(&mut raw).is_err() {
            data.lock().status = "Audio capture stopped".into();
            break;
        }
        let samples: Vec<f32> = raw.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]) * gain).collect();
        let bands = spectrum(&samples, 16000.0);
        let energy: f32 = samples.iter().map(|s| s * s).sum::<f32>() / N as f32;
        avg_energy = avg_energy * 0.95 + energy * 0.05;
        if energy > avg_energy * 1.6 && energy > 1e-4 {
            beat = 1.0;
        } else {
            beat *= 0.92;
        }
        for (s, b) in smooth.iter_mut().zip(bands) {
            *s = if b > *s { b } else { *s * 0.8 + b * 0.2 };
        }
        let mut d = data.lock();
        d.bands = normalize(&smooth, &mut peak);
        d.beat = beat;
    }
}

/// Auto-level: scale bands between a fixed noise floor and a slowly decaying
/// recent peak, so quiet and loud music both use the full 0..1 range.
pub fn normalize(bands: &[f32; BANDS], peak: &mut f32) -> [f32; BANDS] {
    const FLOOR: f32 = 0.2;
    let top = bands.iter().copied().fold(0.0, f32::max);
    *peak = (*peak * 0.997).max(top).max(FLOOR + 0.15);
    bands.map(|b| ((b - FLOOR) / (*peak - FLOOR)).clamp(0.0, 1.0))
}

/// Band levels (0..1, log-spaced 60 Hz – 6 kHz) via Goertzel filters.
pub fn spectrum(samples: &[f32], rate: f32) -> [f32; BANDS] {
    let mut out = [0.0f32; BANDS];
    let n = samples.len() as f32;
    for (i, o) in out.iter_mut().enumerate() {
        let f = 60.0 * (100.0f32).powf(i as f32 / (BANDS - 1) as f32);
        let w = 2.0 * std::f32::consts::PI * f / rate;
        let coeff = 2.0 * w.cos();
        let (mut s1, mut s2) = (0.0f32, 0.0f32);
        for (k, x) in samples.iter().enumerate() {
            // Hann window
            let win = 0.5 - 0.5 * (2.0 * std::f32::consts::PI * k as f32 / n).cos();
            let s = x * win + coeff * s1 - s2;
            s2 = s1;
            s1 = s;
        }
        let power = (s1 * s1 + s2 * s2 - coeff * s1 * s2).max(0.0).sqrt() / (n / 4.0);
        // dB-ish scale into 0..1
        *o = ((20.0 * (power + 1e-6).log10() + 60.0) / 60.0).clamp(0.0, 1.0);
    }
    out
}

// ---------------- screen ----------------

fn average(px: &[Rgb]) -> Rgb {
    if px.is_empty() {
        return Rgb::BLACK;
    }
    let (r, g, b) = px.iter().fold((0u32, 0u32, 0u32), |a, c| (a.0 + c.r as u32, a.1 + c.g as u32, a.2 + c.b as u32));
    let n = px.len() as u32;
    Rgb::new((r / n) as u8, (g / n) as u8, (b / n) as u8)
}

/// Colour of the screen edge nearest to canvas point (x, y).
pub fn edge_color(px: &[Rgb], x: f32, y: f32) -> Rgb {
    const W: usize = 16;
    const H: usize = 9;
    if px.len() < W * H {
        return Rgb::BLACK;
    }
    let (dx, dy) = (x.min(1.0 - x), y.min(1.0 - y));
    let (cx, cy) = if dx < dy {
        (if x < 0.5 { 0 } else { W - 1 }, ((y * H as f32) as usize).min(H - 1))
    } else {
        (((x * W as f32) as usize).min(W - 1), if y < 0.5 { 0 } else { H - 1 })
    };
    px[cy * W + cx]
}

fn screen_worker(data: &Arc<Mutex<ScreenData>>, stop: &Arc<AtomicBool>, child: &Arc<Mutex<Option<Child>>>) -> Result<(), String> {
    let (fd, node) = crate::portal::start_screencast().map_err(|e| format!("Screen access was not granted: {e}"))?;
    let mut c = crate::portal::spawn_frame_reader(fd, node)
        .map_err(|e| format!("Screen capture needs GStreamer with the PipeWire plugin (gst-launch-1.0): {e}"))?;
    let mut out = c.stdout.take().ok_or("no stdout")?;
    let err = c.stderr.take();
    *child.lock() = Some(c);
    data.lock().status = "Following the screen".into();
    let mut frame = vec![0u8; 16 * 9 * 3];
    while !stop.load(Ordering::Relaxed) {
        if out.read_exact(&mut frame).is_err() {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            // Show GStreamer's own reason instead of a bare "stopped".
            let mut why = String::new();
            if let Some(mut e) = err {
                let _ = e.read_to_string(&mut why);
            }
            let line = why.lines().rev().find(|l| l.contains("ERROR") || l.contains("rror")).unwrap_or("").trim().to_string();
            log::warn!("screen capture stopped: {why}");
            return Err(if line.is_empty() { "Screen capture stopped".into() } else { format!("Screen capture stopped: {line}") });
        }
        let px = frame.chunks_exact(3).map(|p| Rgb::new(p[0], p[1], p[2])).collect();
        data.lock().pixels = px;
    }
    Ok(())
}

// ---------------- temperature ----------------

#[derive(Clone, Debug, PartialEq)]
pub struct Sensor {
    /// "chip/label", e.g. "k10temp/Tctl", "amdgpu/edge".
    pub id: String,
    pub path: PathBuf,
}

pub fn list_sensors() -> Vec<Sensor> {
    list_sensors_in(std::path::Path::new("/sys/class/hwmon"))
}

pub fn list_sensors_in(root: &std::path::Path) -> Vec<Sensor> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(root) else { return out };
    for e in rd.flatten() {
        let dir = e.path();
        let chip = std::fs::read_to_string(dir.join("name")).map(|s| s.trim().to_string()).unwrap_or_default();
        let Ok(files) = std::fs::read_dir(&dir) else { continue };
        for f in files.flatten() {
            let n = f.file_name().to_string_lossy().to_string();
            if let Some(idx) = n.strip_prefix("temp").and_then(|r| r.strip_suffix("_input")) {
                let label = std::fs::read_to_string(dir.join(format!("temp{idx}_label")))
                    .map(|s| s.trim().to_string())
                    .unwrap_or(format!("temp{idx}"));
                out.push(Sensor { id: format!("{chip}/{label}"), path: f.path() });
            }
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

fn read_sensor(id: &str) -> Option<f32> {
    let s = list_sensors().into_iter().find(|s| s.id == id).or_else(|| list_sensors().into_iter().next())?;
    let v: f32 = std::fs::read_to_string(&s.path).ok()?.trim().parse().ok()?;
    Some(v / 1000.0)
}

pub fn temperature_color(cfg: &TemperatureConfig, t: f32) -> Rgb {
    let span = (cfg.high_c - cfg.low_c).max(1.0);
    let f = ((t - cfg.low_c) / span).clamp(0.0, 1.0);
    cfg.cold.lerp(cfg.hot, f)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_uses_full_range_and_silence_stays_dark() {
        let mut peak = 0.0;
        let mut quiet = [0.25f32; BANDS];
        quiet[3] = 0.5;
        let n = normalize(&quiet, &mut peak);
        assert!((n[3] - 1.0).abs() < 1e-6);
        assert!(n[0] < 0.2);
        let silent = normalize(&[0.0; BANDS], &mut peak);
        assert!(silent.iter().all(|v| *v == 0.0));
    }

    #[test]
    fn spectrum_finds_a_tone() {
        let rate = 16000.0;
        let tone: Vec<f32> = (0..512).map(|i| (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / rate).sin() * 0.5).collect();
        let b = spectrum(&tone, rate);
        let peak = b.iter().cloned().enumerate().max_by(|a, b| a.1.partial_cmp(&b.1).unwrap()).unwrap().0;
        let f = 60.0 * (100.0f32).powf(peak as f32 / 15.0);
        assert!((700.0..1500.0).contains(&f), "peak band at {f} Hz");
        assert!(spectrum(&[0.0; 512], rate).iter().all(|v| *v < 0.1));
    }

    #[test]
    fn temperature_gradient() {
        let cfg = TemperatureConfig::default();
        assert_eq!(temperature_color(&cfg, 0.0), cfg.cold);
        assert_eq!(temperature_color(&cfg, 200.0), cfg.hot);
    }

    #[test]
    fn edges() {
        let mut px = vec![Rgb::BLACK; 16 * 9];
        px[0] = Rgb::RED; // top-left
        assert_eq!(edge_color(&px, 0.01, 0.02), Rgb::RED);
        assert_eq!(average(&[Rgb::WHITE, Rgb::BLACK]), Rgb::new(127, 127, 127));
    }

    #[test]
    fn hwmon_listing() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path().join("hwmon0");
        std::fs::create_dir_all(&h).unwrap();
        std::fs::write(h.join("name"), "k10temp\n").unwrap();
        std::fs::write(h.join("temp1_input"), "45000\n").unwrap();
        std::fs::write(h.join("temp1_label"), "Tctl\n").unwrap();
        let s = list_sensors_in(t.path());
        assert_eq!(s[0].id, "k10temp/Tctl");
    }
}
