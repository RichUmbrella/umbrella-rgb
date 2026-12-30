// SPDX-License-Identifier: GPL-2.0-or-later
//! Glue between the Slint UI and the device manager.

use crate::manager::{Manager, Running};
use crate::reactive::{AudioStyle, Reactive, ScreenStyle};
use crate::{dbus, permissions, system, tray, Cli};
use parking_lot::Mutex;
use slint::{ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, VecModel};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use umbrella_core::config::{ProcessRule, ScheduleRule, TemperatureConfig, Theme as CfgTheme};
use umbrella_core::effects::PALETTES;
use umbrella_core::profile::grouped_presets;
use umbrella_core::{ColorMode, Direction, EffectConfig, EffectKind, Hsv, Look, Preset, Rgb};
use umbrella_drivers::detect::NoteLevel;

slint::include_modules!();

const WHEEL: usize = 220;
const RING_IN: f32 = 92.0;
const RING_OUT: f32 = 108.0;
const SQ: f32 = 60.0;

#[derive(Default)]
struct UiState {
    device: usize,
    selection: Vec<bool>,
    focused: i32,
    hsv: Hsv,
    wheel_ring: bool,
    grouped: BTreeSet<usize>,
    /// Device ids as of the last refresh, to keep `device` and `grouped` pointing at the same hardware.
    device_ids: Vec<String>,
    /// Recent and saved colours as last sent to the UI.
    shown_colors: Option<(Vec<Rgb>, Vec<Rgb>)>,
    setup_dismissed: bool,
    pending_color: Option<Rgb>,
    // Latest Home colour waiting to go to every device.
    pending_home: Option<Rgb>,
    // Latest overall brightness while its slider moves.
    pending_brightness: Option<u8>,
    last_generation: u64,
    tool_text: String,
}

/// Width:height of the device picture, so rings stay round and strips stay long.
fn picture_aspect(kind: umbrella_core::DeviceType) -> f32 {
    use umbrella_core::DeviceType as T;
    match kind {
        T::Fan | T::Cooler | T::Headset | T::HeadsetStand => 1.0,
        T::Dram => 4.0,
        T::Keyboard => 2.6,
        T::Gpu => 2.4,
        T::Motherboard => 0.9,
        T::LedStrip => 6.0,
        T::Mousemat => 1.8,
        T::Mouse => 0.6,
        _ => 1.4,
    }
}

/// How the device picture draws an LED: 0 light, 1 graphics-card fan ring,
/// 2 logo / light-bar segment, 3 keycap, 4 memory light bar.
fn led_role(kind: umbrella_core::DeviceType, name: &str) -> i32 {
    use umbrella_core::DeviceType as T;
    match kind {
        // A single-LED fan zone ("Left fan") lights the whole fan ring; ring zones ("Left fan 3") are single lights.
        T::Gpu if name.to_lowercase().contains("fan") && !name.ends_with(|c: char| c.is_ascii_digit()) => 1,
        T::Gpu if name.ends_with(|c: char| c.is_ascii_digit()) => 0,
        T::Gpu => 2,
        T::Keyboard => 3,
        T::Dram => 4,
        _ => 0,
    }
}

/// Display name without the vendor prefix (shown separately), the mock marker,
/// or the marketing edition ("GAMING OC 12G"), which goes to the subtitle.
fn short_name(name: &str, vendor: &str) -> String {
    split_name(name, vendor).0
}

fn split_name(name: &str, vendor: &str) -> (String, String) {
    let n = name.strip_prefix(&format!("{vendor} ")).unwrap_or(name);
    let n = n.strip_suffix(" (mock)").unwrap_or(n);
    let words: Vec<&str> = n.split(' ').collect();
    // The edition starts at the first all-capitals word of 4+ letters after the model.
    let cut = words.iter().enumerate().skip(2).find(|(_, w)| w.len() >= 4 && w.chars().all(|c| c.is_ascii_uppercase())).map(|(i, _)| i);
    match cut {
        Some(i) => (words[..i].join(" "), words[i..].join(" ")),
        None => (n.to_string(), String::new()),
    }
}

/// Whether the desktop asks for reduced motion (GNOME, KDE, or UMBRELLA_REDUCED_MOTION=1).
fn reduced_motion() -> bool {
    if let Ok(v) = std::env::var("UMBRELLA_REDUCED_MOTION") {
        return v == "1" || v.eq_ignore_ascii_case("true");
    }
    let gnome = std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "enable-animations"])
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "false");
    if gnome == Some(true) {
        return true;
    }
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
    std::fs::read_to_string(home.join(".config/kdeglobals"))
        .map(|s| s.lines().any(|l| l.trim().replace(' ', "") == "AnimationDurationFactor=0"))
        .unwrap_or(false)
}

/// Smallest distance between two LEDs, in units of the picture's height, so dots never overlap.
fn led_spacing(pts: &[(f32, f32)], aspect: f32) -> f32 {
    let mut best = 1.0f32;
    for (i, a) in pts.iter().enumerate() {
        for b in &pts[i + 1..] {
            let d = ((a.0 - b.0) * aspect).hypot(a.1 - b.1);
            if d > 1e-4 {
                best = best.min(d);
            }
        }
    }
    best
}

fn to_color(c: Rgb) -> slint::Color {
    slint::Color::from_rgb_u8(c.r, c.g, c.b)
}

fn from_color(c: slint::Color) -> Rgb {
    Rgb::new(c.red(), c.green(), c.blue())
}

fn model<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(v))
}

/// Bring a list up to date row by row. A new model would rebuild its widgets on
/// every refresh, which drops clicks in progress, hover and keyboard focus.
/// Returns a model to install when there is none to update yet.
fn sync_rows<T: Clone + PartialEq + 'static>(cur: ModelRc<T>, v: Vec<T>) -> Option<ModelRc<T>> {
    let Some(rows) = cur.as_any().downcast_ref::<VecModel<T>>() else { return Some(model(v)) };
    while rows.row_count() > v.len() {
        rows.remove(rows.row_count() - 1);
    }
    for (i, x) in v.into_iter().enumerate() {
        if i >= rows.row_count() {
            rows.push(x);
        } else if rows.row_data(i).as_ref() != Some(&x) {
            rows.set_row_data(i, x);
        }
    }
    None
}

macro_rules! sync {
    ($ui:expr, $get:ident, $set:ident, $rows:expr) => {
        if let Some(m) = sync_rows($ui.$get(), $rows) {
            $ui.$set(m);
        }
    };
}

/// Show a short message at the bottom of the window.
fn toast(ui: &AppWindow, text: impl Into<SharedString>) {
    ui.set_toast(text.into());
    ui.set_toast_undo(false);
    ui.invoke_toast_shown();
}

/// The colours effects use when no palette is picked: the current one, then saved ones.
fn my_colors(current: Rgb, swatches: &[Rgb]) -> Vec<Rgb> {
    let mut v = vec![current];
    v.extend(swatches.iter().filter(|s| **s != current && **s != Rgb::WHITE).take(2).copied());
    v
}

fn preset_item(m: &Manager, index: usize, group: &str, p: &Preset) -> PresetItem {
    let (cols, fx, kind): (Vec<Rgb>, &str, String) = match &p.look {
        Look::Static { color } => (vec![*color], "Solid", "Single colour".into()),
        Look::Hardware { color, mode, .. } => (vec![*color], "Solid", format!("Device mode: {mode}")),
        Look::Off => (vec![Rgb::BLACK], "Off", "Every light dark".into()),
        Look::Effect { effect } => (
            if effect.colors.is_empty() { vec![Rgb::WHITE] } else { effect.colors.clone() },
            effect.kind.label(),
            effect.kind.label().into(),
        ),
    };
    let g = |i: usize| to_color(cols[i % cols.len()]);
    PresetItem {
        index: index as i32,
        name: p.name.clone().into(),
        group: group.into(),
        builtin: p.builtin,
        active: m.preset_active(p),
        c1: g(0),
        c2: g(1),
        c3: g(2),
        fx: fx.into(),
        kind: kind.into(),
    }
}

/// Draw the hue ring and the saturation/value square for hue `h`.
pub fn render_wheel(hsv: Hsv) -> SharedPixelBuffer<Rgba8Pixel> {
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(WHEEL as u32, WHEEL as u32);
    let c = WHEEL as f32 / 2.0;
    let px = buf.make_mut_slice();
    for y in 0..WHEEL {
        for x in 0..WHEEL {
            let (dx, dy) = (x as f32 + 0.5 - c, y as f32 + 0.5 - c);
            let r = (dx * dx + dy * dy).sqrt();
            let p = &mut px[y * WHEEL + x];
            *p = Rgba8Pixel { r: 0, g: 0, b: 0, a: 0 };
            if (RING_IN..=RING_OUT).contains(&r) {
                let h = (dy.atan2(dx).to_degrees() + 450.0) % 360.0;
                let col = Hsv::new(h, 1.0, 1.0).to_rgb();
                let edge = ((r - RING_IN).min(RING_OUT - r)).clamp(0.0, 1.0);
                *p = Rgba8Pixel { r: col.r, g: col.g, b: col.b, a: (edge * 255.0) as u8 };
            } else if dx.abs() <= SQ && dy.abs() <= SQ {
                let s = (dx + SQ) / (2.0 * SQ);
                let v = 1.0 - (dy + SQ) / (2.0 * SQ);
                let col = Hsv::new(hsv.h, s, v).to_rgb();
                *p = Rgba8Pixel { r: col.r, g: col.g, b: col.b, a: 255 };
            }
        }
    }
    // Markers: hue on the ring, S/V in the square.
    let mut mark = |mx: f32, my: f32| {
        for y in 0..WHEEL {
            for x in 0..WHEEL {
                let d = ((x as f32 - mx).powi(2) + (y as f32 - my).powi(2)).sqrt();
                if (5.0..7.5).contains(&d) {
                    px[y * WHEEL + x] = Rgba8Pixel { r: 255, g: 255, b: 255, a: 255 };
                } else if (7.5..9.0).contains(&d) {
                    px[y * WHEEL + x] = Rgba8Pixel { r: 0, g: 0, b: 0, a: 200 };
                }
            }
        }
    };
    let a = (hsv.h - 90.0).to_radians();
    let rm = (RING_IN + RING_OUT) / 2.0;
    mark(c + rm * a.cos(), c + rm * a.sin());
    mark(c - SQ + hsv.s * 2.0 * SQ, c + SQ - hsv.v * 2.0 * SQ);
    buf
}

/// Map a click on the wheel (0..1 coordinates) to a new HSV.
/// Returns `None` if the point is outside both ring and square.
pub fn wheel_hit(hsv: Hsv, x: f32, y: f32, ring: Option<bool>) -> Option<(Hsv, bool)> {
    let c = WHEEL as f32 / 2.0;
    let (dx, dy) = (x * WHEEL as f32 - c, y * WHEEL as f32 - c);
    let r = (dx * dx + dy * dy).sqrt();
    let in_ring = ring.unwrap_or(r > SQ * 1.42 - 4.0 && r <= RING_OUT + 8.0);
    let in_square = ring.map(|r| !r).unwrap_or(dx.abs() <= SQ + 4.0 && dy.abs() <= SQ + 4.0);
    if in_ring && ring != Some(false) && (ring.is_some() || r > RING_IN - 10.0) {
        let h = (dy.atan2(dx).to_degrees() + 450.0) % 360.0;
        return Some((Hsv::new(h, hsv.s.max(0.05), hsv.v.max(0.05)), true));
    }
    if in_square {
        let s = ((dx + SQ) / (2.0 * SQ)).clamp(0.0, 1.0);
        let v = (1.0 - (dy + SQ) / (2.0 * SQ)).clamp(0.0, 1.0);
        return Some((Hsv::new(hsv.h, s, v), false));
    }
    None
}

type Undo = Box<dyn FnOnce(&mut Manager) -> Result<(), String>>;

struct Ctx {
    undo: RefCell<Option<Undo>>,
    w: slint::Weak<AppWindow>,
    m: Arc<Mutex<Manager>>,
    st: Rc<RefCell<UiState>>,
}

impl Ctx {
    fn ui(&self) -> Option<AppWindow> {
        self.w.upgrade()
    }

    fn status(&self, s: impl Into<SharedString>) {
        if let Some(ui) = self.ui() {
            toast(&ui, s);
        }
        self.undo.take();
    }

    /// A message with an Undo button.
    fn status_undo(&self, s: String, undo: Undo) {
        self.status(s);
        if let Some(ui) = self.ui() {
            ui.set_toast_undo(true);
        }
        *self.undo.borrow_mut() = Some(undo);
    }

    fn color(&self) -> Rgb {
        self.st.borrow().hsv.to_rgb()
    }

    fn show_color(&self) {
        let Some(ui) = self.ui() else { return };
        let st = self.st.borrow();
        let c = st.hsv.to_rgb();
        ui.set_current_color(to_color(c));
        ui.set_hex(c.to_hex().into());
        ui.set_red(c.r as i32);
        ui.set_green(c.g as i32);
        ui.set_blue(c.b as i32);
        ui.set_wheel(Image::from_rgba8(render_wheel(st.hsv)));
    }

    /// New colour from the picker: show it and queue it for the hardware.
    fn pick(&self, c: Rgb, hsv: Option<Hsv>) {
        {
            let mut st = self.st.borrow_mut();
            st.hsv = hsv.unwrap_or_else(|| c.to_hsv());
            st.pending_color = Some(c);
        }
        self.show_color();
    }

    /// Flush the picked colour, then add it to the recent list (once per finished pick).
    fn commit_color(&self) {
        self.flush_color();
        self.flush_home_color();
        let c = self.color();
        let recent: Vec<slint::Color> = {
            let mut m = self.m.lock();
            m.remember_color(c);
            m.settings.recent_colors.iter().take(10).map(|c| to_color(*c)).collect()
        };
        if let Some(ui) = self.ui() {
            sync!(ui, get_recent, set_recent, recent);
        }
        // Keep the change-check in refresh_all in step with what was just shown.
        self.st.borrow_mut().shown_colors = None;
    }

    /// Write the latest Home colour to every device (coalesced picker drags).
    fn flush_home_color(&self) {
        let Some(col) = self.st.borrow_mut().pending_home.take() else { return };
        {
            let mut m = self.m.lock();
            if !matches!(m.running, Running::Nothing) {
                m.set_effect(None);
            }
            let p = Preset { name: String::new(), look: Look::Static { color: col }, builtin: false };
            m.apply_preset(&p, &[]);
        }
        self.refresh_all();
    }

    fn flush_color(&self) {
        let pending = self.st.borrow_mut().pending_color.take();
        let Some(c) = pending else { return };
        let (dev, leds) = {
            let st = self.st.borrow();
            (st.device, st.selection.iter().enumerate().filter(|(_, s)| **s).map(|(i, _)| i).collect::<Vec<_>>())
        };
        let mut m = self.m.lock();
        if dev < m.devices.len() {
            // A hand-picked colour wins over any running effect or reactive mode.
            if !matches!(m.running, Running::Nothing) {
                m.set_effect(None);
            }
            m.set_led_colors(dev, &leds, c);
        }
    }

    fn flush_brightness(&self) {
        let Some(b) = self.st.borrow_mut().pending_brightness.take() else { return };
        let mut m = self.m.lock();
        let mut st = self.st.borrow_mut();
        let seen = st.last_generation == m.generation;
        m.set_brightness(b);
        if seen {
            // The slider already shows it; a refresh would pull the thumb back mid-drag.
            st.last_generation = m.generation;
        }
    }

    fn refresh_presets(&self, ui: &AppWindow, m: &Manager) {
        let mut all: Vec<PresetItem> = grouped_presets().iter().enumerate().map(|(i, (g, p))| preset_item(m, i, g, p)).collect();
        let builtins = all.len();
        all.extend(m.user_presets.iter().enumerate().map(|(i, p)| preset_item(m, builtins + i, "Yours", p)));
        let mut quick: Vec<PresetItem> = all[builtins..].iter().rev().take(3).cloned().collect();
        quick.extend(all.iter().take(6 - quick.len()).cloned());
        sync!(ui, get_quick_presets, set_quick_presets, quick);
        let group = ui.get_preset_group();
        all.retain(|p| group == "All" || p.group == group);
        sync!(ui, get_presets, set_presets, all);
    }

    /// Show the running effect's settings in the Effects page.
    fn refresh_fx(&self, ui: &AppWindow, m: &Manager, current: Rgb) {
        let mine = my_colors(current, &m.settings.swatches);
        let item = |name: &str, c: &[Rgb]| PaletteItem {
            name: name.into(),
            c1: to_color(c[0]),
            c2: to_color(c[1 % c.len()]),
            c3: to_color(c[2 % c.len()]),
        };
        let mut shown = mine.clone();
        if let Running::Effect(f) = &m.running {
            ui.set_fx_kind(EffectKind::ALL.iter().position(|k| *k == f.kind).unwrap_or(0) as i32);
            ui.set_fx_speed(f.speed as f32);
            ui.set_fx_dir(Direction::ALL.iter().position(|d| *d == f.direction).unwrap_or(0) as i32);
            ui.set_fx_sync(f.synced);
            if f.kind.uses_colors() && !f.colors.is_empty() {
                let known = PALETTES.iter().position(|(_, c)| c[..] == f.colors[..]).map(|i| i as i32 + 1);
                ui.set_fx_palette(if f.colors == mine { 0 } else { known.unwrap_or(-1) });
                shown = f.colors.clone();
            }
        }
        if let Some((_, c)) = usize::try_from(ui.get_fx_palette() - 1).ok().and_then(|i| PALETTES.get(i)) {
            shown = c.to_vec();
        }
        ui.set_fx_colors(item("", &shown));
        let mut rows = vec![item("My colours", &mine)];
        rows.extend(PALETTES.iter().map(|(n, c)| item(n, c)));
        sync!(ui, get_palettes, set_palettes, rows);
    }

    fn refresh_all(&self) {
        let Some(ui) = self.ui() else { return };
        let m = self.m.lock();
        let mut st = self.st.borrow_mut();
        // The UI keeps devices by index; after hot-plug the list can reorder, so map by id.
        let ids: Vec<String> = m.devices.iter().map(|d| d.info().id.clone()).collect();
        if ids != st.device_ids {
            let remap = |i: usize| st.device_ids.get(i).and_then(|id| ids.iter().position(|x| x == id));
            let device = remap(st.device).unwrap_or(0);
            let grouped: BTreeSet<usize> = st.grouped.iter().filter_map(|&i| remap(i)).collect();
            st.device = device;
            st.grouped = grouped;
            st.selection.clear();
            st.device_ids = ids;
        }
        sync!(
            ui,
            get_devices,
            set_devices,
            m.devices
                .iter()
                .enumerate()
                .map(|(i, d)| DeviceItem {
                    name: d.info().name.clone().into(),
                    short: short_name(&d.info().name, &d.info().vendor).into(),
                    kind: d.info().kind.label().into(),
                    vendor: d.info().vendor.clone().into(),
                    driver: d.info().driver.clone().into(),
                    error: d.error.clone().unwrap_or_default().into(),
                    selected: i == st.device,
                    grouped: st.grouped.contains(&i),
                })
                .collect()
        );
        ui.set_current_device(st.device as i32);
        sync!(ui, get_profiles, set_profiles, m.profiles.iter().map(|p| SharedString::from(p.name.as_str())).collect());
        ui.set_current_profile(
            m.active_profile.as_ref().and_then(|a| m.profiles.iter().position(|p| &p.name == a)).map(|i| i as i32).unwrap_or(-1),
        );
        self.refresh_presets(&ui, &m);
        ui.set_grouped_count(st.grouped.len() as i32);
        if st.pending_brightness.is_none() {
            ui.set_global_brightness(m.brightness as f32);
        }
        self.refresh_fx(&ui, &m, st.hsv.to_rgb());
        ui.set_all_off(m.all_off);
        ui.set_effect_running(!matches!(m.running, Running::Nothing));
        ui.set_effect_name(
            match &m.running {
                Running::Effect(f) => f.kind.label().to_string(),
                Running::Reactive => "reactive lighting".into(),
                Running::Nothing => String::new(),
            }
            .into(),
        );
        ui.set_reactive_status(m.reactive.as_ref().map(|r| r.status()).unwrap_or_default().into());
        ui.set_reactive_name(m.reactive.as_ref().map(|r| r.label()).unwrap_or_default().into());
        // New models rebuild the swatch rows and drop keyboard focus, so only replace them on change.
        let colors = (m.settings.recent_colors.clone(), m.settings.swatches.clone());
        if st.shown_colors.as_ref() != Some(&colors) {
            sync!(ui, get_recent, set_recent, colors.0.iter().take(10).map(|c| to_color(*c)).collect());
            sync!(ui, get_swatches, set_swatches, colors.1.iter().take(8).map(|c| to_color(*c)).collect());
            st.shown_colors = Some(colors);
        }
        let rule = |left: &str, right: &str| RuleItem { left: left.into(), right: right.into() };
        sync!(ui, get_process_rules, set_process_rules, m.settings.process_rules.iter().map(|r| rule(&r.process, &r.profile)).collect());
        sync!(ui, get_schedule_rules, set_schedule_rules, m.settings.schedule.iter().map(|r| rule(&r.time, &r.profile)).collect());
        ui.set_start_on_login(m.settings.start_on_login);
        ui.set_openrgb_enabled(m.settings.openrgb_enabled);
        ui.set_openrgb_host(m.settings.openrgb_host.clone().into());
        ui.set_openrgb_port(m.settings.openrgb_port as i32);
        ui.set_ram_enabled(m.settings.smbus_ram_enabled);
        ui.set_fps(m.settings.fps as i32);
        ui.set_restore_on_start(m.settings.restore_on_start);
        ui.set_minimize_to_tray(m.settings.minimize_to_tray);
        ui.set_sound_effects(m.settings.sound_effects);
        crate::sound::set_enabled(m.settings.sound_effects);
        ui.set_config_dir(m.config_dir().display().to_string().into());
        let errors = m.devices.iter().filter(|d| d.error.is_some()).count();
        let warnings = m.notes.iter().filter(|n| n.level == NoteLevel::Warning).count();
        ui.set_status(
            format!(
                "{} {}{}{}",
                m.devices.len(),
                if m.devices.len() == 1 { "device" } else { "devices" },
                if errors > 0 { format!(", {errors} with errors") } else { String::new() },
                if warnings > 0 {
                    format!(" · {warnings} {} in Tools", if warnings == 1 { "message" } else { "messages" })
                } else {
                    String::new()
                }
            )
            .into(),
        );
        st.last_generation = m.generation;
        drop(st);
        drop(m);
        self.refresh_device();
    }

    /// Three sample colours per device (start, middle, end) for the Home device cards.
    fn refresh_device_glow(&self, ui: &AppWindow, m: &Manager) {
        let to = |c: Rgb| slint::Color::from_rgb_u8(c.r, c.g, c.b);
        let rows: Vec<GlowItem> = (0..m.devices.len())
            .map(|i| {
                let d = &m.devices[i];
                let colors: Vec<Rgb> = match m.last_frame(i) {
                    _ if m.all_off => vec![Rgb::BLACK],
                    Some(f) if !f.is_empty() => f.to_vec(),
                    _ => d.state.colors.clone(),
                };
                if colors.is_empty() {
                    let k = to(Rgb::BLACK);
                    return GlowItem { a: k, b: k, c: k };
                }
                let pick = |k: usize| to(colors[(k * (colors.len() - 1)) / 2]);
                GlowItem { a: pick(0), b: pick(1), c: pick(2) }
            })
            .collect();
        sync!(ui, get_device_glow, set_device_glow, rows);
    }

    fn refresh_device(&self) {
        let Some(ui) = self.ui() else { return };
        let m = self.m.lock();
        self.refresh_device_glow(&ui, &m);
        let mut st = self.st.borrow_mut();
        let Some(d) = m.devices.get(st.device) else {
            sync!(ui, get_leds, set_leds, vec![]);
            sync!(ui, get_modes, set_modes, vec![]);
            ui.set_device_kind("".into());
            ui.set_device_info("".into());
            ui.set_device_title("".into());
            ui.set_can_save(false);
            sync!(ui, get_slots, set_slots, vec![]);
            ui.set_mode_has_speed(false);
            ui.set_mode_has_brightness(false);
            ui.set_mode_has_colors(false);
            ui.set_mode_has_direction(false);
            ui.set_selected_count(0);
            return;
        };
        let info = d.info();
        let n = info.led_count();
        if st.selection.len() != n {
            st.selection = vec![false; n];
        }
        let live = m.last_frame(st.device);
        let colors: Vec<Rgb> = match live {
            Some(f) if !m.all_off => f.to_vec(),
            _ if m.all_off => vec![Rgb::BLACK; n],
            _ => d.state.colors.clone(),
        };
        let leds: Vec<LedItem> = info
            .leds()
            .enumerate()
            .map(|(i, (_, l))| LedItem {
                x: l.x,
                y: l.y,
                color: to_color(colors.get(i).copied().unwrap_or(Rgb::BLACK)),
                selected: st.selection[i],
                name: l.name.clone().into(),
                role: led_role(info.kind, &l.name),
            })
            .collect();
        let aspect = picture_aspect(info.kind);
        ui.set_device_aspect(aspect);
        ui.set_led_spacing(led_spacing(&leds.iter().map(|l| (l.x, l.y)).collect::<Vec<_>>(), aspect));
        sync!(ui, get_leds, set_leds, leds);
        ui.set_focused_led(st.focused);
        ui.set_selected_count(st.selection.iter().filter(|s| **s).count() as i32);
        ui.set_device_kind(info.kind.label().into());
        let (title, edition) = split_name(&info.name, &info.vendor);
        let vendor = if edition.is_empty() { info.vendor.clone() } else { format!("{} {edition}", info.vendor) };
        ui.set_device_info(format!("{vendor} · {} · {}", info.driver, info.location).into());
        ui.set_device_title(title.into());
        sync!(ui, get_modes, set_modes, info.modes.iter().map(|m| SharedString::from(m.name.as_str())).collect());
        let mi = d.state.mode.min(info.modes.len().saturating_sub(1));
        ui.set_current_mode(mi as i32);
        if let Some(mode) = info.modes.get(mi) {
            ui.set_mode_has_speed(mode.has_speed);
            ui.set_mode_has_brightness(mode.has_brightness);
            ui.set_mode_has_colors(mode.color_mode != ColorMode::None);
            ui.set_mode_has_direction(mode.has_direction);
        }
        ui.set_speed(d.state.speed as f32);
        ui.set_brightness(d.state.brightness as f32);
        ui.set_can_save(d.ctrl.supports_save());
        let slots = d
            .ctrl
            .finder()
            .map(|(key, n)| {
                m.slot_roles(&key, n)
                    .into_iter()
                    .enumerate()
                    .map(|(i, (role, name))| SlotItem { slot: i as i32, role, name: name.into() })
                    .collect()
            })
            .unwrap_or_default();
        sync!(ui, get_slots, set_slots, slots);
    }

    /// Lightweight periodic update: live LED colours while effects run, and
    /// a full refresh when the manager changed behind our back (D-Bus, tray,
    /// automation, hot-plug).
    fn tick(&self) {
        // A background rescan or resume restore can hold the manager for seconds; skip frames instead of freezing.
        // An effect on real hardware holds it for most of each frame, so wait for the gap between two frames.
        let Some(m) = self.m.try_lock_for(Duration::from_millis(30)) else { return };
        let (gen, running) = (m.generation, !m.all_off && !matches!(m.running, Running::Nothing));
        drop(m);
        self.flush_color();
        self.flush_home_color();
        self.flush_brightness();
        // Nothing to draw while the window is closed to the tray.
        let Some(ui) = self.ui().filter(|ui| ui.window().is_visible()) else { return };
        // Presets, Effects and Home show moving previews.
        if matches!(ui.get_page(), 1 | 2 | 7) && !Theme::get(&ui).get_reduce_motion() {
            ui.set_phase((ui.get_phase() + 0.0165) % 1.0);
        }
        if gen != self.st.borrow().last_generation {
            self.refresh_all();
        } else if running {
            self.refresh_device();
            let m = self.m.lock();
            ui.set_reactive_status(m.reactive.as_ref().map(|r| r.status()).unwrap_or_default().into());
            ui.set_reactive_name(m.reactive.as_ref().map(|r| r.label()).unwrap_or_default().into());
            ui.set_reactive_level(m.reactive.as_ref().map(|r| r.level()).unwrap_or(0.0));
        }
    }

    /// The effect as set up on the Effects page.
    fn chosen_effect(&self, ui: &AppWindow, kind: EffectKind) -> EffectConfig {
        let m = self.m.lock();
        let picked = usize::try_from(ui.get_fx_palette() - 1).ok().and_then(|i| PALETTES.get(i));
        let colors = match (&m.running, picked) {
            (_, Some((_, c))) => c.to_vec(),
            // -1: a preset brought its own colours, so keep those.
            (Running::Effect(f), None) if ui.get_fx_palette() < 0 && !f.colors.is_empty() => f.colors.clone(),
            _ => my_colors(self.color(), &m.settings.swatches),
        };
        EffectConfig {
            kind,
            speed: ui.get_fx_speed().round() as u8,
            direction: Direction::ALL.get(ui.get_fx_dir() as usize).copied().unwrap_or_default(),
            colors,
            synced: ui.get_fx_sync(),
        }
    }

    fn update_setup(&self) {
        let Some(ui) = self.ui() else { return };
        let blocked = self.m.lock().permission_denied.clone();
        let s = permissions::check(&blocked);
        let mut details = Vec::new();
        if !s.i2c_dev_loaded {
            details.push("The i2c-dev module is not loaded.".to_string());
        }
        if !s.blocked.is_empty() {
            details.push(format!("No access yet to: {}", s.blocked.iter().take(6).cloned().collect::<Vec<_>>().join(", ")));
        }
        if !s.pkexec_available {
            details.push("pkexec is missing, so the button can't ask for your password. See the README for the manual commands.".into());
        }
        ui.set_setup_details(details.join("\n").into());
        ui.set_setup_hints(s.hints.join("\n\n").into());
        ui.set_setup_installed(s.rules_installed);
        let dismissed = self.st.borrow().setup_dismissed;
        ui.set_setup_needed(s.needs_setup() && !dismissed);
    }

    fn set_tool_text(&self, t: String) {
        if let Some(ui) = self.ui() {
            ui.set_tool_text(t.clone().into());
        }
        self.st.borrow_mut().tool_text = t;
    }
}

/// Give the window the app id `umbrella-rgb` (Wayland app_id, X11 WM_CLASS) so the
/// desktop matches it to umbrella-rgb.desktop: taskbar, title bar and switcher then
/// show the app icon instead of a generic one.
fn select_backend() {
    use slint::winit_030::winit::platform::{wayland::WindowAttributesExtWayland, x11::WindowAttributesExtX11};
    let r = slint::BackendSelector::new()
        .with_winit_window_attributes_hook(|a| {
            let a = WindowAttributesExtWayland::with_name(a, "umbrella-rgb", "umbrella-rgb");
            WindowAttributesExtX11::with_name(a, "umbrella-rgb", "umbrella-rgb")
        })
        .select();
    if let Err(e) = r {
        log::warn!("could not set the window app id: {e}");
    }
}

pub fn run(cli: &Cli) -> anyhow::Result<()> {
    select_backend();
    let ui = AppWindow::new()?;
    let m = crate::start_backend(cli);
    // The picker starts on the last colour the user chose.
    let first = m.lock().settings.recent_colors.first().copied().unwrap_or(Rgb::WHITE);
    let st = Rc::new(RefCell::new(UiState { hsv: first.to_hsv(), focused: -1, ..Default::default() }));
    let ctx = Rc::new(Ctx { undo: RefCell::default(), w: ui.as_weak(), m: m.clone(), st: st.clone() });

    {
        let g = m.lock();
        Theme::get(&ui).set_dark(g.settings.theme == CfgTheme::Dark);
        Theme::get(&ui).set_reduce_motion(reduced_motion());
        ui.set_mock(cli.mock);
        if !g.settings.tour_done {
            ui.set_tour_step(1);
        }
        let labels = |f: fn(EffectKind) -> bool| model(EffectKind::ALL.iter().map(|k| f(*k)).collect());
        ui.set_fx_kinds(model(EffectKind::ALL.iter().map(|k| SharedString::from(k.label())).collect()));
        ui.set_fx_colored(labels(EffectKind::uses_colors));
        ui.set_fx_directional(labels(EffectKind::uses_direction));
        let mut groups: Vec<SharedString> = vec!["All".into()];
        for (g, _) in grouped_presets() {
            if !groups.iter().any(|x| x == g) {
                groups.push(g.into());
            }
        }
        groups.push("Yours".into());
        ui.set_preset_groups(model(groups));
        let t = &g.settings.temperature;
        ui.set_temp_low(t.low_c.round() as i32);
        ui.set_temp_high(t.high_c.round() as i32);
        ui.set_temp_sensor(crate::reactive::list_sensors().iter().position(|s| s.id == t.sensor).unwrap_or(0) as i32);
        ui.set_sensors(model(crate::reactive::list_sensors().into_iter().map(|s| SharedString::from(s.id)).collect()));
    }
    // Undocumented: open a given page (used for documentation screenshots).
    if let Some(p) = std::env::var("UMBRELLA_START_PAGE").ok().and_then(|v| v.parse::<i32>().ok()) {
        ui.set_page(p);
        ui.set_tour_step(0);
    }
    ctx.show_color();
    ctx.refresh_all();
    ctx.update_setup();

    // ---------------- D-Bus + tray ----------------
    let weak = ui.as_weak();
    let show: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        let w = weak.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = w.upgrade() {
                let _ = ui.show();
                ui.window().set_minimized(false);
            }
        });
    });
    let _dbus = if cli.mock {
        None
    } else {
        match dbus::serve(m.clone(), show.clone()) {
            Ok(c) => Some(c),
            Err(e) => {
                log::warn!("D-Bus service not available: {e}");
                None
            }
        }
    };
    let show2 = show.clone();
    let tray_handle = tray::spawn(
        m.clone(),
        Arc::new(move |a| match a {
            tray::TrayAction::Show => show2(),
            tray::TrayAction::Quit => {
                let _ = slint::invoke_from_event_loop(|| {
                    let _ = slint::quit_event_loop();
                });
            }
        }),
    );
    let has_tray = tray_handle.is_some();
    {
        let m = m.clone();
        ui.window().on_close_requested(move || {
            if has_tray && m.lock().settings.minimize_to_tray {
                slint::CloseRequestResponse::HideWindow
            } else {
                let _ = slint::quit_event_loop();
                slint::CloseRequestResponse::HideWindow
            }
        });
    }

    // ---------------- devices and LEDs ----------------
    {
        let c = ctx.clone();
        ui.on_select_device(move |i| {
            if i < 0 {
                // Group checkbox for device -i-1.
                let d = (-i - 1) as usize;
                let mut st = c.st.borrow_mut();
                if !st.grouped.remove(&d) {
                    st.grouped.insert(d);
                }
            } else {
                let mut st = c.st.borrow_mut();
                st.device = i as usize;
                st.selection.clear();
                st.focused = -1;
            }
            c.refresh_all();
        });
    }
    {
        let c = ctx.clone();
        ui.on_led_pressed(move |i, additive| {
            if i < 0 {
                return;
            }
            {
                let mut st = c.st.borrow_mut();
                let i = i as usize;
                if i >= st.selection.len() {
                    return;
                }
                if additive {
                    st.selection[i] = !st.selection[i];
                } else {
                    let was = st.selection[i] && st.selection.iter().filter(|s| **s).count() == 1;
                    st.selection.iter_mut().for_each(|s| *s = false);
                    st.selection[i] = !was;
                }
                st.focused = i as i32;
            }
            // Picking an LED shows its colour in the picker.
            let col = {
                let m = c.m.lock();
                let st = c.st.borrow();
                m.devices.get(st.device).and_then(|d| d.state.colors.get(i as usize).copied())
            };
            if let Some(col) = col {
                c.st.borrow_mut().hsv = col.to_hsv();
                c.show_color();
            }
            c.refresh_device();
        });
    }
    {
        let c = ctx.clone();
        ui.on_rect_selected(move |x0, y0, x1, y1, additive| {
            if (x1 - x0).abs() < 0.01 && (y1 - y0).abs() < 0.01 {
                return; // a click, handled by the LED itself
            }
            {
                let m = c.m.lock();
                let mut st = c.st.borrow_mut();
                let Some(d) = m.devices.get(st.device) else { return };
                let pts: Vec<(f32, f32)> = d.info().leds().map(|(_, l)| (l.x, l.y)).collect();
                if !additive {
                    st.selection.iter_mut().for_each(|s| *s = false);
                }
                for (i, (x, y)) in pts.into_iter().enumerate() {
                    // The picture converts the box to LED coordinates; the margin covers the dot radius.
                    if x >= x0 - 0.03 && x <= x1 + 0.03 && y >= y0 - 0.03 && y <= y1 + 0.03 {
                        if let Some(s) = st.selection.get_mut(i) {
                            *s = true;
                        }
                    }
                }
            }
            c.refresh_device();
        });
    }
    {
        let c = ctx.clone();
        ui.on_select_all_leds(move || {
            c.st.borrow_mut().selection.iter_mut().for_each(|s| *s = true);
            c.refresh_device();
        });
    }
    {
        let c = ctx.clone();
        ui.on_clear_selection(move || {
            c.st.borrow_mut().selection.iter_mut().for_each(|s| *s = false);
            c.refresh_device();
        });
    }
    {
        let c = ctx.clone();
        ui.on_focus_moved(move |d| {
            {
                let mut st = c.st.borrow_mut();
                let n = st.selection.len() as i32;
                if n > 0 {
                    st.focused = (st.focused + d).rem_euclid(n);
                }
            }
            c.refresh_device();
        });
    }

    // ---------------- mode, speed, brightness ----------------
    {
        let c = ctx.clone();
        ui.on_mode_changed(move |i| {
            let dev = c.st.borrow().device;
            let mut m = c.m.lock();
            if let Some(d) = m.devices.get(dev) {
                let mut s = d.state.clone();
                s.mode = i.max(0) as usize;
                m.set_state(dev, s);
            }
            drop(m);
            c.refresh_device();
        });
    }
    {
        let c = ctx.clone();
        ui.on_speed_changed(move |v| {
            let dev = c.st.borrow().device;
            let mut m = c.m.lock();
            if let Some(d) = m.devices.get(dev) {
                let mut s = d.state.clone();
                s.speed = v.round() as u8;
                m.set_state(dev, s);
            }
        });
    }
    {
        let c = ctx.clone();
        ui.on_brightness_changed(move |v| {
            let dev = c.st.borrow().device;
            let mut m = c.m.lock();
            if let Some(d) = m.devices.get(dev) {
                let mut s = d.state.clone();
                s.brightness = v.round() as u8;
                m.set_state(dev, s);
            }
        });
    }
    {
        let c = ctx.clone();
        ui.on_global_brightness_changed(move |v| {
            c.st.borrow_mut().pending_brightness = Some(v.round() as u8);
        });
    }
    {
        let c = ctx.clone();
        ui.on_toggle_all_off(move || {
            let mut m = c.m.lock();
            let v = !m.all_off;
            m.set_all_off(v);
            crate::sound::play(if v { crate::sound::Sfx::Off } else { crate::sound::Sfx::On });
        });
    }
    {
        let c = ctx.clone();
        ui.on_slot_role(move |slot, role, name| {
            let dev = c.st.borrow().device;
            let mut m = c.m.lock();
            let Some((key, _)) = m.finder_of(dev) else { return };
            let id = m.devices[dev].info().id.clone();
            m.set_slot_role(&key, slot.max(0) as usize, role, &name);
            // Stay on the same device if it still exists, else the first one.
            let idx = m.device_index(&id).unwrap_or(0);
            drop(m);
            c.st.borrow_mut().device = idx;
            c.refresh_all();
        });
    }
    {
        // LED finder: each slot flashes white for 3.2 s; "Yes" credits the slot
        // that is flashing (or the previous one within 0.5 s of a change).
        struct Finder {
            key: String,
            total: usize,
            slot: usize,
            since: std::time::Instant,
            lit: Option<bool>,
            found: Vec<usize>,
        }
        let finder: Rc<RefCell<Option<Finder>>> = Rc::new(RefCell::new(None));
        let timer = Rc::new(slint::Timer::default());
        const STEP: Duration = Duration::from_millis(3200);
        let finish = {
            let (c, f, t) = (ctx.clone(), finder.clone(), timer.clone());
            Rc::new(move |save: bool| {
                t.stop();
                let Some(fd) = f.borrow_mut().take() else { return };
                let n = fd.found.len();
                c.m.lock().finder_end(&fd.key, save.then_some(fd.found.as_slice()));
                if let Some(ui) = c.w.upgrade() {
                    ui.set_finder_open(false);
                }
                c.refresh_all();
                if save {
                    c.status(match n {
                        0 => "No fans marked. Nothing changed.".to_string(),
                        1 => "Found 1 fan slot. It now has its own card; rename it under Fans and LEDs.".to_string(),
                        n => format!("Found {n} fan slots. Each now has its own card; rename them under Fans and LEDs."),
                    });
                }
            })
        };
        {
            let (c, f, t, finish) = (ctx.clone(), finder.clone(), timer.clone(), finish.clone());
            ui.on_find_fans(move || {
                let dev = c.st.borrow().device;
                let Some((key, total)) = c.m.lock().finder_of(dev) else { return };
                *f.borrow_mut() = Some(Finder { key, total, slot: 0, since: std::time::Instant::now(), lit: None, found: Vec::new() });
                if let Some(ui) = c.w.upgrade() {
                    ui.set_finder_total(total as i32);
                    ui.set_finder_step(0);
                    ui.set_finder_found(0);
                    ui.set_finder_credited(false);
                    ui.set_finder_open(true);
                }
                let (c2, f2, finish2) = (c.clone(), f.clone(), finish.clone());
                t.start(slint::TimerMode::Repeated, Duration::from_millis(100), move || {
                    let mut done = false;
                    if let Some(fd) = f2.borrow_mut().as_mut() {
                        if fd.since.elapsed() >= STEP {
                            fd.slot += 1;
                            fd.since = std::time::Instant::now();
                            fd.lit = None;
                            if let Some(ui) = c2.w.upgrade() {
                                ui.set_finder_step(fd.slot as i32);
                                ui.set_finder_credited(fd.found.contains(&fd.slot));
                            }
                        }
                        if fd.slot >= fd.total {
                            done = true;
                        } else {
                            // 400 ms on, 400 ms off.
                            let on = (fd.since.elapsed().as_millis() / 400) % 2 == 0;
                            if fd.lit != Some(on) {
                                fd.lit = Some(on);
                                c2.m.lock().finder_show(&fd.key, on.then_some(fd.slot));
                            }
                        }
                    }
                    if done {
                        finish2(true);
                    }
                });
            });
        }
        {
            let (c, f) = (ctx.clone(), finder.clone());
            ui.on_finder_yes(move || {
                let mut b = f.borrow_mut();
                let Some(fd) = b.as_mut() else { return };
                let slot = if fd.slot > 0 && fd.since.elapsed() < Duration::from_millis(500) { fd.slot - 1 } else { fd.slot };
                if !fd.found.contains(&slot) {
                    fd.found.push(slot);
                    crate::sound::play(crate::sound::Sfx::On);
                }
                if let Some(ui) = c.w.upgrade() {
                    ui.set_finder_found(fd.found.len() as i32);
                    ui.set_finder_credited(fd.found.contains(&fd.slot));
                }
            });
        }
        ui.on_finder_cancel(move || finish(false));
    }
    {
        let c = ctx.clone();
        ui.on_save_to_device(move || {
            let dev = c.st.borrow().device;
            let r = c.m.lock().save_to_device(dev);
            c.status(match r {
                Ok(()) => "Saved to the device. It will keep this look when the app is closed.".to_string(),
                Err(e) => e,
            });
        });
    }
    {
        let c = ctx.clone();
        ui.on_group_selected_devices(move || {
            let (dev, group) = {
                let st = c.st.borrow();
                (st.device, st.grouped.clone())
            };
            if group.is_empty() {
                c.status("Tick the devices you want in the list first.");
                return;
            }
            let col = c.color();
            let mut m = c.m.lock();
            let mode_name = m.devices.get(dev).and_then(|d| d.info().modes.get(d.state.mode).map(|x| x.name.clone())).unwrap_or_default();
            let (speed, br) = m.devices.get(dev).map(|d| (d.state.speed, d.state.brightness)).unwrap_or((50, 100));
            for &i in &group {
                let Some(d) = m.devices.get(i) else { continue };
                let info = d.info().clone();
                let mut s = d.state.clone();
                s.mode = info.mode_index(&mode_name).or_else(|| info.mode_index("Static")).or(info.direct_mode()).unwrap_or(0);
                s.set_all(col);
                if s.mode_colors.is_empty() {
                    s.mode_colors = vec![col];
                }
                s.speed = speed;
                s.brightness = br;
                m.set_state(i, s);
            }
            drop(m);
            c.status(format!("Applied to {} device(s).", group.len()));
        });
    }

    // ---------------- colour picker ----------------
    {
        let c = ctx.clone();
        ui.on_wheel_pressed(move |x, y| {
            let hsv = c.st.borrow().hsv;
            if let Some((n, ring)) = wheel_hit(hsv, x, y, None) {
                c.st.borrow_mut().wheel_ring = ring;
                c.pick(n.to_rgb(), Some(n));
            }
        });
    }
    {
        let c = ctx.clone();
        ui.on_wheel_dragged(move |x, y| {
            let (hsv, ring) = {
                let st = c.st.borrow();
                (st.hsv, st.wheel_ring)
            };
            if let Some((n, _)) = wheel_hit(hsv, x, y, Some(ring)) {
                c.pick(n.to_rgb(), Some(n));
            }
        });
    }
    {
        let c = ctx.clone();
        ui.on_hex_entered(move |t| match t.parse::<Rgb>() {
            Ok(col) => {
                c.pick(col, None);
                c.commit_color();
            }
            Err(e) => c.status(e.to_string()),
        });
    }
    {
        let c = ctx.clone();
        ui.on_rgb_entered(move |r, g, b| {
            c.pick(Rgb::new(r.clamp(0, 255) as u8, g.clamp(0, 255) as u8, b.clamp(0, 255) as u8), None);
            c.commit_color();
        });
    }
    {
        let c = ctx.clone();
        ui.on_use_color(move |col| {
            c.pick(from_color(col), None);
            c.commit_color();
        });
    }
    {
        let c = ctx.clone();
        ui.on_wheel_released(move || c.commit_color());
    }
    {
        let c = ctx.clone();
        ui.on_home_effect(move |kind| {
            c.st.borrow_mut().grouped.clear();
            if let Some(ui) = c.w.upgrade() {
                ui.invoke_start_effect(kind);
            }
        });
    }
    {
        let c = ctx.clone();
        ui.on_home_color(move |col| {
            // Dragging fires this on every mouse move: keep only the latest
            // colour; the UI tick writes it (see flush_home_color).
            let col = from_color(col);
            c.pick(col, None);
            let mut st = c.st.borrow_mut();
            st.pending_color = None;
            st.pending_home = Some(col);
        });
    }
    {
        let c = ctx.clone();
        ui.on_home_color_done(move || c.commit_color());
    }
    {
        let c = ctx.clone();
        ui.on_home_hex_entered(move |t| match t.parse::<Rgb>() {
            Ok(col) => {
                c.pick(col, None);
                {
                    let mut st = c.st.borrow_mut();
                    st.pending_color = None;
                    st.pending_home = Some(col);
                }
                c.commit_color();
            }
            Err(e) => c.status(e.to_string()),
        });
    }
    {
        let c = ctx.clone();
        ui.on_save_swatch(move || {
            let col = c.color();
            let mut m = c.m.lock();
            m.settings.swatches.retain(|x| *x != col);
            m.settings.swatches.insert(0, col);
            m.settings.swatches.truncate(8);
            m.save_settings();
        });
    }
    {
        let c = ctx.clone();
        ui.on_eyedropper(move || {
            // The portal waits for the user's click, so run it off the UI thread.
            let w = c.w.clone();
            std::thread::spawn(move || {
                let r = crate::portal::pick_color();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = w.upgrade() {
                        match r {
                            Ok(col) => ui.invoke_hex_entered(col.to_hex().into()),
                            Err(e) => toast(&ui, format!("Eyedropper: {e}")),
                        }
                    }
                });
            });
        });
    }

    // ---------------- profiles ----------------
    {
        let c = ctx.clone();
        ui.on_profile_selected(move |i| {
            let name = c.m.lock().profiles.get(i.max(0) as usize).map(|p| p.name.clone());
            if let Some(n) = name {
                let r = c.m.lock().apply_profile(&n);
                if r.is_ok() {
                    crate::sound::play(crate::sound::Sfx::On);
                }
                c.status(match r {
                    Ok(t) => format!("Profile '{n}' applied in {} ms", t.as_millis()),
                    Err(e) => e,
                });
            }
        });
    }
    {
        let c = ctx.clone();
        ui.on_save_profile(move |name| {
            let name = name.trim().to_string();
            if name.is_empty() {
                c.status("Type a name for the profile first.");
                return;
            }
            let r = c.m.lock().save_profile(&name);
            c.status(match r {
                Ok(()) => format!("Saved profile '{name}'."),
                Err(e) => format!("Could not save: {e}"),
            });
        });
    }
    {
        let c = ctx.clone();
        ui.on_rename_profile(move |name| {
            let cur = c.m.lock().active_profile.clone();
            if let Some(cur) = cur {
                if name.trim().is_empty() {
                    c.status("Type the new name first.");
                    return;
                }
                let r = c.m.lock().rename_profile(&cur, name.trim());
                if let Err(e) = r {
                    c.status(e);
                }
            }
        });
    }
    {
        let c = ctx.clone();
        ui.on_delete_profile(move || {
            let cur = c.m.lock().active_profile.clone();
            if let Some(cur) = cur {
                let mut m = c.m.lock();
                let old = m.profiles.iter().find(|p| p.name == cur).cloned();
                let (rules, schedule) = (m.settings.process_rules.clone(), m.settings.schedule.clone());
                let r = m.delete_profile(&cur);
                drop(m);
                match (r, old) {
                    (Ok(()), Some(p)) => {
                        c.status_undo(format!("Deleted profile '{cur}'."), Box::new(move |m| m.restore_profile(p, rules, schedule)))
                    }
                    (Err(e), _) => c.status(e),
                    _ => {}
                }
            }
        });
    }

    // ---------------- presets ----------------
    {
        let c = ctx.clone();
        ui.on_apply_preset(move |i| {
            let targets: Vec<usize> = c.st.borrow().grouped.iter().copied().collect();
            let mut m = c.m.lock();
            if let Some(p) = m.all_presets().get(i as usize).cloned() {
                m.apply_preset(&p, &targets);
            }
        });
    }
    {
        let c = ctx.clone();
        ui.on_rename_preset(move |i, name| {
            let mut m = c.m.lock();
            if let Some(p) = m.all_presets().get(i as usize).cloned() {
                if let Err(e) = m.rename_preset(&p.name, &name) {
                    drop(m);
                    c.status(e);
                }
            }
        });
    }
    {
        let c = ctx.clone();
        ui.on_duplicate_preset(move |i| {
            let mut m = c.m.lock();
            if let Some(p) = m.all_presets().get(i as usize).cloned() {
                let r = m.duplicate_preset(&p.name);
                drop(m);
                if let Err(e) = r {
                    c.status(e);
                }
            }
        });
    }
    {
        let c = ctx.clone();
        ui.on_delete_preset(move |i| {
            let mut m = c.m.lock();
            if let Some(p) = m.all_presets().get(i as usize).cloned() {
                let r = m.delete_preset(&p.name);
                drop(m);
                match r {
                    Ok(()) => {
                        c.status_undo(format!("Deleted preset '{}'.", p.name), Box::new(move |m| m.add_preset(&p.name, p.look).map(|_| ())))
                    }
                    Err(e) => c.status(e),
                }
            }
        });
    }
    {
        let c = ctx.clone();
        ui.on_save_preset(move |name| {
            let col = c.color();
            let mut m = c.m.lock();
            let look = match &m.running {
                Running::Effect(f) => Look::Effect { effect: f.clone() },
                _ => Look::Static { color: col },
            };
            let r = m.add_preset(if name.trim().is_empty() { "My preset" } else { name.trim() }, look);
            drop(m);
            c.status(match r {
                Ok(n) => format!("Saved preset '{n}'."),
                Err(e) => e,
            });
        });
    }

    // ---------------- effects and reactive ----------------
    {
        let c = ctx.clone();
        ui.on_start_effect(move |kind| {
            let (Some(k), Some(ui)) = (EffectKind::from_label(&kind), c.ui()) else { return };
            let fx = c.chosen_effect(&ui, k);
            let targets: Vec<usize> = c.st.borrow().grouped.iter().copied().collect();
            let mut m = c.m.lock();
            for (i, d) in m.devices.iter_mut().enumerate() {
                d.excluded_from_effects = !targets.is_empty() && !targets.contains(&i);
            }
            m.set_effect(Some(fx));
            crate::sound::play(crate::sound::Sfx::On);
        });
    }
    {
        let c = ctx.clone();
        // A setting changed: apply it to the running effect, on the same devices.
        ui.on_tweak_effect(move || {
            let Some(ui) = c.ui() else { return };
            let kind = match &c.m.lock().running {
                Running::Effect(f) => Some(f.kind),
                _ => None,
            };
            if let Some(k) = kind {
                let fx = c.chosen_effect(&ui, k);
                let mut m = c.m.lock();
                // Dimmed or switched off stays that way while settings change.
                let off = m.all_off;
                m.set_effect(Some(fx));
                if off {
                    m.set_all_off(true);
                }
            }
            c.refresh_all();
        });
    }
    {
        let c = ctx.clone();
        ui.on_filter_presets(move || {
            if let Some(ui) = c.ui() {
                c.refresh_presets(&ui, &c.m.lock());
            }
        });
    }
    {
        let c = ctx.clone();
        ui.on_untick_devices(move || {
            c.st.borrow_mut().grouped.clear();
            c.refresh_all();
        });
    }
    {
        let c = ctx.clone();
        ui.on_undo(move || {
            let Some(undo) = c.undo.take() else { return };
            let r = undo(&mut c.m.lock());
            c.status(match r {
                Ok(()) => "Brought back.".to_string(),
                Err(e) => e,
            });
        });
    }
    {
        let c = ctx.clone();
        ui.on_stop_effect(move || {
            c.m.lock().set_effect(None);
            crate::sound::play(crate::sound::Sfx::Off);
        });
    }
    {
        let c = ctx.clone();
        ui.on_start_audio(move |style| {
            let st = if style == "beat" { AudioStyle::BeatPulse } else { AudioStyle::Spectrum };
            let col = c.color();
            let gain = c.m.lock().settings.audio_gain;
            c.m.lock().set_reactive(Some(Reactive::audio(st, col, gain)));
        });
    }
    {
        let c = ctx.clone();
        ui.on_start_screen(move |style| {
            let st = if style == "edges" { ScreenStyle::Edges } else { ScreenStyle::Average };
            c.m.lock().set_reactive(Some(Reactive::screen(st)));
        });
    }
    {
        let c = ctx.clone();
        ui.on_start_temperature(move |sensor, lo, hi| {
            let mut m = c.m.lock();
            let cfg =
                TemperatureConfig { sensor: sensor.to_string(), low_c: lo, high_c: hi.max(lo + 1.0), ..m.settings.temperature.clone() };
            m.settings.temperature = cfg.clone();
            m.save_settings();
            m.set_reactive(Some(Reactive::temperature(cfg)));
        });
    }
    {
        let c = ctx.clone();
        ui.on_stop_reactive(move || c.m.lock().set_reactive(None));
    }

    // ---------------- setup, tour, theme, settings ----------------
    {
        let c = ctx.clone();
        ui.on_run_setup(move || {
            let tables = c.m.lock().tables.clone();
            c.status("Waiting for your password…");
            let w = c.w.clone();
            let m = c.m.clone();
            std::thread::spawn(move || {
                let r = permissions::run_setup(&tables, true);
                if r.is_ok() {
                    // Give udev a moment, then look again.
                    std::thread::sleep(Duration::from_millis(1500));
                    m.lock().rescan();
                }
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = w.upgrade() {
                        toast(
                            &ui,
                            match r {
                                Ok(_) => "Setup done. Devices rescanned.".to_string(),
                                Err(e) => e,
                            },
                        );
                        ui.invoke_tour_next();
                    }
                });
            });
        });
    }
    {
        let c = ctx.clone();
        ui.on_undo_setup(move || {
            let tables = c.m.lock().tables.clone();
            c.status("Waiting for your password…");
            let w = c.w.clone();
            // pkexec waits for the password dialog: keep the window responsive meanwhile.
            std::thread::spawn(move || {
                let r = permissions::run_setup(&tables, false);
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = w.upgrade() {
                        toast(&ui, r.unwrap_or_else(|e| e));
                        // tour-next refreshes the setup state (update_setup) without moving the tour.
                        ui.invoke_tour_next();
                    }
                });
            });
        });
    }
    {
        let c = ctx.clone();
        ui.on_dismiss_setup(move || {
            c.st.borrow_mut().setup_dismissed = true;
            c.update_setup();
        });
    }
    {
        let c = ctx.clone();
        ui.on_tour_next(move || {
            c.update_setup();
            if let Some(ui) = c.ui() {
                if ui.get_tour_step() == 0 {
                    let mut m = c.m.lock();
                    if !m.settings.tour_done {
                        m.settings.tour_done = true;
                        m.save_settings();
                    }
                }
            }
        });
    }
    {
        let c = ctx.clone();
        ui.on_toggle_theme(move || {
            let dark = c.ui().map(|u| Theme::get(&u).get_dark()).unwrap_or(true);
            let mut m = c.m.lock();
            m.settings.theme = if dark { CfgTheme::Dark } else { CfgTheme::Light };
            m.save_settings();
        });
    }
    {
        let c = ctx.clone();
        ui.on_settings_changed(move || {
            let Some(ui) = c.ui() else { return };
            let mut m = c.m.lock();
            let s = &mut m.settings;
            let autostart_changed = s.start_on_login != ui.get_start_on_login();
            s.start_on_login = ui.get_start_on_login();
            s.openrgb_enabled = ui.get_openrgb_enabled();
            s.openrgb_host = ui.get_openrgb_host().to_string();
            s.openrgb_port = ui.get_openrgb_port().clamp(1, 65535) as u16;
            s.smbus_ram_enabled = ui.get_ram_enabled();
            s.fps = umbrella_core::effects::clamp_fps(ui.get_fps().max(0) as u32);
            s.restore_on_start = ui.get_restore_on_start();
            s.minimize_to_tray = ui.get_minimize_to_tray();
            s.sound_effects = ui.get_sound_effects();
            crate::sound::set_enabled(s.sound_effects);
            let on = s.start_on_login;
            m.save_settings();
            drop(m);
            if autostart_changed {
                if let Err(e) = system::set_autostart(on) {
                    c.status(format!("Could not change start on login: {e}"));
                }
            }
        });
    }
    {
        let c = ctx.clone();
        ui.on_rescan(move || {
            // Can take seconds with slow buses, so keep it off the UI thread.
            let Some(ui) = c.ui() else { return };
            ui.set_scanning(true);
            let (w, m) = (c.w.clone(), c.m.clone());
            std::thread::spawn(move || {
                let n = {
                    let mut g = m.lock();
                    g.rescan();
                    g.devices.len()
                };
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = w.upgrade() {
                        ui.set_scanning(false);
                        toast(&ui, format!("Found {n} {}.", if n == 1 { "device" } else { "devices" }));
                        // Refreshes the setup state without moving the tour.
                        ui.invoke_tour_next();
                    }
                });
            });
        });
    }
    {
        let c = ctx.clone();
        ui.on_tool(move |which| {
            let (tables, mock) = {
                let m = c.m.lock();
                (m.tables.clone(), m.mock)
            };
            // --mock promises no hardware access, and these tools probe real buses.
            if mock && (which == "unknown" || which == "gpu") {
                c.set_tool_text(
                    "This tool reads real hardware, so it is off while Umbrella RGB runs with virtual devices (--mock).".into(),
                );
                return;
            }
            match which.as_str() {
                "unknown" => c.set_tool_text(umbrella_drivers::unknown::report("/sys".as_ref(), "/dev".as_ref(), &tables)),
                "gpu" => {
                    let mut t = umbrella_drivers::unknown::gpu_debug_dump("/sys".as_ref(), "/dev".as_ref(), &tables);
                    let mut m = c.m.lock();
                    for f in &m.gpu_findings {
                        t.push_str(&format!("\nDetection for {}:\n", f.pci.id_line()));
                        for p in &f.probes {
                            t.push_str(&format!("  {} 0x{:02X} {}: {}\n", p.adapter, p.address, p.controller, p.outcome));
                        }
                    }
                    for d in m.devices.iter_mut() {
                        if d.info().kind == umbrella_core::DeviceType::Gpu {
                            if let Some(s) = d.ctrl.debug_info() {
                                t.push_str(&format!("\n{s}"));
                            }
                        }
                    }
                    drop(m);
                    c.set_tool_text(t);
                }
                "notes" => {
                    let m = c.m.lock();
                    let mut t = String::new();
                    for n in &m.notes {
                        t.push_str(&format!("{} {}\n\n", if n.level == NoteLevel::Warning { "⚠" } else { "•" }, n.text));
                    }
                    for d in &m.devices {
                        if let Some(e) = &d.error {
                            t.push_str(&format!("⚠ {}: {e}\n", d.info().name));
                        }
                    }
                    for p in &m.permission_denied {
                        t.push_str(&format!("⚠ No permission for {p}. Run the setup in Settings.\n"));
                    }
                    if t.is_empty() {
                        t = "No messages.".into();
                    }
                    drop(m);
                    c.set_tool_text(t);
                }
                "save" => {
                    let text = c.st.borrow().tool_text.clone();
                    let path = std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("umbrella-rgb-report.txt");
                    match std::fs::write(&path, text) {
                        Ok(()) => c.status(format!("Saved to {}", path.display())),
                        Err(e) => c.status(format!("Could not save: {e}")),
                    }
                }
                _ => {}
            }
        });
    }
    {
        let c = ctx.clone();
        ui.on_copy_tool_text(move || {
            let text = c.st.borrow().tool_text.clone();
            let ok = ["wl-copy", "xclip -selection clipboard", "xsel -b -i"].iter().any(|cmd| {
                let mut parts = cmd.split(' ');
                let bin = parts.next().unwrap_or_default();
                std::process::Command::new(bin)
                    .args(parts)
                    .stdin(std::process::Stdio::piped())
                    .spawn()
                    .and_then(|mut ch| {
                        use std::io::Write;
                        ch.stdin.take().map(|mut s| s.write_all(text.as_bytes())).transpose()?;
                        ch.wait()
                    })
                    .is_ok_and(|s| s.success())
            });
            c.status(if ok { "Copied." } else { "Select the text and press Ctrl+C to copy it." });
        });
    }
    {
        let c = ctx.clone();
        ui.on_add_process_rule(move |p, prof| {
            if p.trim().is_empty() {
                return;
            }
            let mut m = c.m.lock();
            m.settings.process_rules.push(ProcessRule { process: p.trim().to_string(), profile: prof.to_string() });
            m.save_settings();
        });
    }
    {
        let c = ctx.clone();
        ui.on_remove_process_rule(move |i| {
            let mut m = c.m.lock();
            if (i as usize) < m.settings.process_rules.len() {
                m.settings.process_rules.remove(i as usize);
                m.save_settings();
            }
        });
    }
    {
        let c = ctx.clone();
        ui.on_add_schedule_rule(move |t, prof| {
            let r = ScheduleRule { time: t.trim().to_string(), profile: prof.to_string(), weekdays: vec![] };
            if r.minutes().is_none() {
                c.status("Use 24-hour HH:MM, for example 22:30.");
                return;
            }
            let mut m = c.m.lock();
            m.settings.schedule.push(r);
            m.save_settings();
        });
    }
    {
        let c = ctx.clone();
        ui.on_remove_schedule_rule(move |i| {
            let mut m = c.m.lock();
            if (i as usize) < m.settings.schedule.len() {
                m.settings.schedule.remove(i as usize);
                m.save_settings();
            }
        });
    }
    {
        let c = ctx.clone();
        ui.on_export_settings(move || {
            let path = std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("umbrella-rgb-settings.toml");
            let r = c.m.lock().store.export_bundle(&path);
            c.status(match r {
                Ok(()) => format!("Exported to {}", path.display()),
                Err(e) => e.to_string(),
            });
        });
    }
    {
        let c = ctx.clone();
        ui.on_import_settings(move || {
            let path = std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("umbrella-rgb-settings.toml");
            let mut m = c.m.lock();
            match m.store.import_bundle(&path) {
                Ok(b) => {
                    m.settings = b.settings;
                    m.profiles = m.store.list_profiles().unwrap_or_default();
                    m.user_presets = m.store.load_presets().unwrap_or_default();
                    m.save_settings();
                    let (dark, autostart) = (m.settings.theme == CfgTheme::Dark, m.settings.start_on_login);
                    drop(m);
                    if let Err(e) = crate::system::set_autostart(autostart) {
                        log::warn!("autostart: {e}");
                    }
                    if let Some(ui) = c.w.upgrade() {
                        Theme::get(&ui).set_dark(dark);
                    }
                    c.refresh_all();
                    c.status(format!("Imported {}", path.display()));
                }
                Err(e) => {
                    drop(m);
                    c.status(format!("Could not import {}: {e}", path.display()));
                }
            }
        });
    }

    // Undocumented: open a given device (used for documentation screenshots).
    if let Ok(style) = std::env::var("UMBRELLA_START_AUDIO") {
        ui.invoke_start_audio(style.into());
    }
    if let Some(d) = std::env::var("UMBRELLA_START_DEVICE").ok().and_then(|v| v.parse::<i32>().ok()) {
        ui.invoke_select_device(d);
        if std::env::var_os("UMBRELLA_START_FINDER").is_some() {
            ui.invoke_find_fans();
        }
    }

    // ---------------- periodic refresh ----------------
    let timer = slint::Timer::default();
    {
        let c = ctx.clone();
        timer.start(slint::TimerMode::Repeated, Duration::from_millis(66), move || c.tick());
    }

    if !cli.minimized {
        ui.show()?;
    }
    slint::run_event_loop_until_quit()?;
    if let Some(h) = tray_handle {
        h.shutdown().wait();
    }
    // Leave the lights as they are. Save the look, and stop a reactive worker
    // without set_reactive(None), which would forget it for the next start.
    {
        let mut g = m.lock();
        g.save_last_session();
        g.reactive = None;
        // The effects thread keeps the Manager alive, so controllers would never be
        // dropped: close them now so deferred writes (Fusion2 hub apply) go out.
        g.close();
    }
    let _ = ui.window().hide();
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn led_spacing_uses_aspect() {
        // Eight LEDs in a row across a 4:1 strip are 0.5 picture-heights apart.
        let pts: Vec<(f32, f32)> = (0..8).map(|i| ((i as f32 + 0.5) / 8.0, 0.5)).collect();
        assert!((super::led_spacing(&pts, 4.0) - 0.5).abs() < 1e-4);
        assert_eq!(super::led_spacing(&[(0.5, 0.5)], 1.0), 1.0);
    }

    use super::*;

    #[test]
    fn wheel_ring_and_square() {
        let base = Hsv::new(0.0, 1.0, 1.0);
        // Top of the ring is hue 0 (red); right is 90°.
        let (h, ring) = wheel_hit(base, 0.5, (110.0 - 100.0) / 220.0, None).unwrap();
        assert!(ring);
        assert!(h.h < 5.0 || h.h > 355.0, "{}", h.h);
        let (h, ring) = wheel_hit(base, (110.0 + 100.0) / 220.0, 0.5, None).unwrap();
        assert!(ring && (h.h - 90.0).abs() < 5.0);
        // Centre of the square: half saturation, half value.
        let (h, ring) = wheel_hit(base, 0.5, 0.5, None).unwrap();
        assert!(!ring);
        assert!((h.s - 0.5).abs() < 0.02 && (h.v - 0.5).abs() < 0.02);
        // Top-right corner of the square: full saturation and value.
        let (h, _) = wheel_hit(base, (110.0 + SQ) / 220.0, (110.0 - SQ) / 220.0, None).unwrap();
        assert!(h.s > 0.98 && h.v > 0.98);
        let img = render_wheel(base);
        assert_eq!(img.width(), WHEEL as u32);
    }
}
