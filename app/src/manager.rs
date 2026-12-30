// SPDX-License-Identifier: GPL-2.0-or-later
//! The device manager: owns every controller, applies states, presets and
//! profiles, runs the effects loop, and turns hardware errors into messages.

use crate::openrgb_backend;
use crate::reactive::{AudioStyle, Reactive};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use umbrella_core::config::{ConfigStore, ProcessRule, ScheduleRule, Settings, SlotRole};
use umbrella_core::{builtin_presets, Canvas, ColorMode, DeviceInfo, DeviceState, EffectConfig, Look, Preset, Profile, Rgb};
use umbrella_drivers::detect::{DetectOptions, Note, NoteLevel, RamModule};
use umbrella_drivers::{DeviceTables, RgbController, Throttle};

pub struct Managed {
    pub ctrl: Box<dyn RgbController>,
    pub state: DeviceState,
    pub error: Option<String>,
    pub throttle: Throttle,
    /// When true, software effects skip this device (it keeps its own mode).
    pub excluded_from_effects: bool,
    last_keepalive: Instant,
    /// The state still has to be sent: the device was written a moment ago, or the write failed.
    dirty: bool,
    failed_writes: u8,
    flush_failed: bool,
}

/// What was on before automation switched profiles.
pub struct Remembered {
    look: Profile,
    reactive: String,
    profile: Option<String>,
    all_off: bool,
}

impl Managed {
    fn new(mut ctrl: Box<dyn RgbController>) -> Self {
        let state = ctrl.read_state().unwrap_or_else(|| ctrl.info().default_state());
        let throttle = Throttle::new(ctrl.info().min_write_interval_ms);
        Managed {
            ctrl,
            state,
            error: None,
            throttle,
            excluded_from_effects: false,
            last_keepalive: Instant::now(),
            dirty: false,
            failed_writes: 0,
            flush_failed: false,
        }
    }

    pub fn info(&self) -> &DeviceInfo {
        self.ctrl.info()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Running {
    Nothing,
    Effect(EffectConfig),
    Reactive,
}

pub struct Manager {
    pub devices: Vec<Managed>,
    pub settings: Settings,
    pub store: ConfigStore,
    pub profiles: Vec<Profile>,
    pub user_presets: Vec<Preset>,
    pub active_profile: Option<String>,
    pub brightness: u8,
    pub all_off: bool,
    pub running: Running,
    pub reactive: Option<Reactive>,
    pub notes: Vec<Note>,
    pub permission_denied: Vec<String>,
    pub mock: bool,
    pub tables: DeviceTables,
    pub gpu_findings: Vec<umbrella_drivers::detect::GpuFinding>,
    canvas: Option<(Canvas, Vec<usize>, bool)>,
    start: Instant,
    frame_bufs: Vec<Vec<Rgb>>,
    /// Bumped whenever something the UI shows changes.
    pub generation: u64,
    /// The LED finder owns the lights while this is set.
    pub finder_on: bool,
    /// Saved look for the next start; keeps devices that are missing this run.
    last_session: Profile,
    saved_gen: u64,
    save_due: Option<Instant>,
}

impl Manager {
    pub fn new(store: ConfigStore, mock: bool) -> Self {
        let settings = store.load_settings().unwrap_or_else(|e| {
            // Keep the unreadable file: the next save would replace it with defaults.
            let f = store.dir().join("settings.toml");
            let _ = std::fs::copy(&f, f.with_extension("toml.broken"));
            log::warn!("{e}; using default settings (old file kept as settings.toml.broken)");
            Settings::default()
        });
        let profiles = store.list_profiles().unwrap_or_default();
        let user_presets = store.load_presets().unwrap_or_default();
        let tables = DeviceTables::load(Some(&store.dir().join("devices")));
        let last_session = store.load_last_session().ok().flatten().unwrap_or_else(|| Profile::new("Last session"));
        Manager {
            devices: Vec::new(),
            brightness: 100,
            settings,
            store,
            profiles,
            user_presets,
            active_profile: None,
            all_off: false,
            running: Running::Nothing,
            reactive: None,
            notes: Vec::new(),
            permission_denied: Vec::new(),
            mock,
            tables,
            gpu_findings: Vec::new(),
            canvas: None,
            start: Instant::now(),
            frame_bufs: Vec::new(),
            generation: 0,
            finder_on: false,
            last_session,
            saved_gen: 0,
            save_due: None,
        }
    }

    fn touch(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }

    pub fn note(&mut self, level: NoteLevel, text: impl Into<String>) {
        self.notes.push(Note { level, text: text.into() });
        if self.notes.len() > 50 {
            self.notes.remove(0);
        }
        self.touch();
    }

    /// Detect all devices: native first, OpenRGB second, duplicates hidden.
    pub fn scan(&mut self) {
        self.devices.clear();
        self.notes.clear();
        self.permission_denied.clear();
        self.canvas = None;
        let mut list: Vec<Box<dyn RgbController>> = if self.mock {
            umbrella_drivers::mock::devices_with(&self.settings.slot_roles)
        } else {
            let mut opts = DetectOptions::system(self.tables.clone());
            opts.slot_roles = self.settings.slot_roles.clone();
            if self.settings.smbus_ram_enabled {
                opts.ram = self.ram_modules();
            }
            let r = umbrella_drivers::detect(&opts);
            self.notes = r.notes;
            self.permission_denied = r.permission_denied;
            self.gpu_findings = r.gpus;
            r.controllers
        };
        if self.settings.openrgb_enabled && !self.mock {
            if let Some((_client, orgb)) = openrgb_backend::connect(&self.settings.openrgb_host, self.settings.openrgb_port) {
                let natives: Vec<DeviceInfo> = list.iter().map(|c| c.info().clone()).collect();
                let refs: Vec<&DeviceInfo> = natives.iter().collect();
                let mut hidden = 0;
                for d in orgb {
                    if openrgb_backend::is_duplicate(d.info(), &refs, std::path::Path::new("/sys")) {
                        hidden += 1;
                        continue;
                    }
                    list.push(d);
                }
                if hidden > 0 {
                    self.note(
                        NoteLevel::Info,
                        format!("{hidden} device(s) found by both Umbrella RGB and OpenRGB; using the built-in driver."),
                    );
                }
            }
        }
        for c in list {
            // Every code path assumes at least one mode; a device reporting none can't be driven anyway.
            if c.info().modes.is_empty() {
                self.note(NoteLevel::Warning, format!("{} reports no lighting modes and was skipped.", c.info().name));
                continue;
            }
            self.devices.push(Managed::new(c));
        }
        log::info!("{} device(s) ready", self.devices.len());
        self.touch();
    }

    /// Look for devices again. Every device keeps its look; one that was
    /// unplugged and came back gets the look it had last.
    pub fn rescan(&mut self) {
        let old: BTreeMap<String, (DeviceState, bool)> =
            self.devices.iter().map(|d| (d.info().id.clone(), (d.state.clone(), d.excluded_from_effects))).collect();
        self.scan();
        for i in 0..self.devices.len() {
            let id = self.devices[i].info().id.clone();
            let found = old.get(&id).cloned().or_else(|| self.last_session.devices.get(&id).map(|s| (s.clone(), false)));
            if let Some((s, excluded)) = found {
                if s.colors.len() == self.devices[i].state.colors.len() {
                    self.devices[i].state = s;
                }
                self.devices[i].excluded_from_effects = excluded;
            }
            self.write_state(i);
        }
    }

    /// The finder key and slot count of device `i` (multi-slot controllers only).
    pub fn finder_of(&self, i: usize) -> Option<(String, usize)> {
        self.devices.get(i)?.ctrl.finder()
    }

    /// Per slot of a controller: (role 0 board / 1 fan / 2 deleted, fan name).
    pub fn slot_roles(&self, key: &str, slots: usize) -> Vec<(i32, String)> {
        (0..slots)
            .map(|s| match self.settings.slot_roles.iter().find(|r| r.device == key && r.slot == s) {
                Some(r) if r.hidden => (2, String::new()),
                Some(r) => (1, r.name.clone()),
                None => (0, String::new()),
            })
            .collect()
    }

    /// Mark a slot as board (0), a named fan (1) or deleted (2), then rebuild the devices.
    pub fn set_slot_role(&mut self, key: &str, slot: usize, role: i32, name: &str) {
        self.settings.slot_roles.retain(|r| !(r.device == key && r.slot == slot));
        if role == 1 || role == 2 {
            let name = if role == 1 && name.trim().is_empty() { self.next_fan_name() } else { name.trim().to_string() };
            self.settings.slot_roles.push(SlotRole { device: key.into(), slot, name, hidden: role == 2 });
        }
        self.save_settings();
        self.rescan();
    }

    fn next_fan_name(&self) -> String {
        (1..).map(|n| format!("Fans {n}")).find(|n| !self.settings.slot_roles.iter().any(|r| &r.name == n)).expect("unbounded")
    }

    /// LED finder: light one slot of controller `key` (None = all dark).
    pub fn finder_show(&mut self, key: &str, slot: Option<usize>) {
        self.finder_on = true;
        if let Some(d) = self.devices.iter_mut().find(|d| d.ctrl.finder().is_some_and(|(k, _)| k == key)) {
            if let Err(e) = d.ctrl.finder_show(slot, Rgb::WHITE) {
                log::warn!("LED finder: {e}");
            }
        }
    }

    /// End the finder. With `fans`, those slots become fans (keeping existing names).
    pub fn finder_end(&mut self, key: &str, fans: Option<&[usize]>) {
        self.finder_on = false;
        match fans {
            Some(found) if !found.is_empty() => {
                for &s in found {
                    let keep = self.settings.slot_roles.iter().any(|r| r.device == key && r.slot == s && !r.hidden);
                    if !keep {
                        let name = self.next_fan_name();
                        self.settings.slot_roles.retain(|r| !(r.device == key && r.slot == s));
                        self.settings.slot_roles.push(SlotRole { device: key.into(), slot: s, name, hidden: false });
                    }
                }
                self.save_settings();
                self.rescan();
            }
            _ => {
                for i in 0..self.devices.len() {
                    self.write_state(i);
                }
            }
        }
        self.touch();
    }

    fn ram_modules(&self) -> Vec<RamModule> {
        self.settings.ram_modules().into_iter().map(|(controller, bus, address)| RamModule { controller, bus, address }).collect()
    }

    pub fn device_index(&self, id: &str) -> Option<usize> {
        self.devices.iter().position(|d| d.info().id == id || d.info().name.eq_ignore_ascii_case(id))
    }

    /// The state actually sent to hardware, with global brightness applied.
    fn effective(&self, d: &Managed, s: &DeviceState) -> DeviceState {
        let mut e = s.clone();
        let g = self.brightness;
        if g >= 100 {
            return e;
        }
        let Some(m) = d.info().modes.get(s.mode.min(d.info().modes.len().saturating_sub(1))) else {
            return e;
        };
        if m.has_brightness {
            e.brightness = ((s.brightness as u32 * g as u32) / 100) as u8;
        } else {
            let f = g as f32 / 100.0;
            e.colors.iter_mut().for_each(|c| *c = c.scale(f));
            e.mode_colors.iter_mut().for_each(|c| *c = c.scale(f));
        }
        e
    }

    /// `s` with every light dark, using the device's own "Off" mode if it has one.
    fn off_state(info: &DeviceInfo, s: &DeviceState) -> DeviceState {
        let mut s = s.clone();
        match info.mode_index("Off") {
            Some(m) => s.mode = m,
            None => {
                s.mode = info.direct_mode().unwrap_or(0);
                s.set_all(Rgb::BLACK);
            }
        }
        s.fit_to(info);
        s
    }

    /// Whether the effects loop paints device `i`, so its own state must not be sent.
    fn effect_drives(&self, i: usize) -> bool {
        !self.all_off
            && !matches!(self.running, Running::Nothing)
            && !self.devices[i].excluded_from_effects
            && self.devices[i].info().direct_mode().is_some()
    }

    /// Send device `i` what it should show now. Never waits: a device written
    /// a moment ago gets the newest state on a later tick instead.
    fn write_state(&mut self, i: usize) {
        self.devices[i].dirty = true;
        self.devices[i].failed_writes = 0;
        if self.effect_drives(i) {
            self.devices[i].dirty = false;
        } else if self.devices[i].throttle.try_acquire() {
            self.send_state(i);
        }
    }

    fn send_state(&mut self, i: usize) {
        let s = &self.devices[i].state;
        let eff = if self.all_off { Self::off_state(self.devices[i].info(), s) } else { self.effective(&self.devices[i], s) };
        let d = &mut self.devices[i];
        let had_error = d.error.is_some();
        match d.ctrl.apply(&eff) {
            Ok(()) => {
                d.dirty = false;
                d.error = None;
            }
            Err(e) => {
                log::warn!("{}: {e}", d.info().name);
                d.error = Some(e.to_string());
                // One bus hiccup shouldn't leave the old colour on: try twice more.
                d.failed_writes += 1;
                d.dirty = d.failed_writes < 3;
            }
        }
        if had_error != d.error.is_some() {
            self.touch();
        }
    }

    /// Send what is still waiting, then let go of the controllers.
    pub fn close(&mut self) {
        for i in 0..self.devices.len() {
            while self.devices[i].dirty && !self.effect_drives(i) {
                self.devices[i].throttle.acquire_blocking();
                self.send_state(i);
            }
        }
        self.devices.clear();
    }

    /// Set one device's state (from the UI, CLI or D-Bus).
    pub fn set_state(&mut self, i: usize, mut s: DeviceState) {
        if i >= self.devices.len() {
            return;
        }
        s.fit_to(self.devices[i].info());
        self.devices[i].state = s;
        // A device the user sets by hand leaves any running effect.
        if !matches!(self.running, Running::Nothing) {
            self.devices[i].excluded_from_effects = true;
            self.canvas = None;
        }
        self.all_off = false;
        // Set by hand one after another, the last device ends the effect.
        if !matches!(self.running, Running::Nothing) && !(0..self.devices.len()).any(|k| self.effect_drives(k)) {
            return self.set_effect(None);
        }
        self.write_state(i);
        self.touch();
    }

    /// Paint selected LEDs of a device a colour, in its per-LED mode.
    pub fn set_led_colors(&mut self, i: usize, leds: &[usize], c: Rgb) {
        if i >= self.devices.len() {
            return;
        }
        let mut s = self.devices[i].state.clone();
        let info = self.devices[i].info();
        let Some(m) = info.modes.get(s.mode.min(info.modes.len().saturating_sub(1))) else {
            return;
        };
        if m.color_mode != ColorMode::PerLed {
            if let Some(pm) = info.modes.iter().position(|m| m.color_mode == ColorMode::PerLed && !m.is_direct).or(info.direct_mode()) {
                s.mode = pm;
            }
        }
        let n = s.colors.len();
        if leds.is_empty() {
            s.colors.iter_mut().for_each(|x| *x = c);
        } else {
            for &l in leds.iter().filter(|&&l| l < n) {
                s.colors[l] = c;
            }
        }
        if let Some(mc) = s.mode_colors.first_mut() {
            *mc = c;
        }
        self.set_state(i, s);
    }

    /// Add a colour the user settled on to the recent list. Called once per pick, not per drag frame.
    pub fn remember_color(&mut self, c: Rgb) {
        if self.settings.recent_colors.first() != Some(&c) {
            self.settings.push_recent(c);
            let _ = self.store.save_settings(&self.settings);
        }
    }

    pub fn set_brightness(&mut self, b: u8) {
        self.brightness = b.min(100);
        if !self.all_off {
            for i in 0..self.devices.len() {
                self.write_state(i);
            }
        }
        self.touch();
    }

    /// "All lights off" / back on.
    pub fn set_all_off(&mut self, off: bool) {
        self.all_off = off;
        for i in 0..self.devices.len() {
            self.write_state(i);
        }
        self.touch();
    }

    pub fn all_presets(&self) -> Vec<Preset> {
        let mut v = builtin_presets();
        v.extend(self.user_presets.iter().cloned());
        v
    }

    /// A preset by name. The user's own win, so a new built-in never takes over their name.
    pub fn find_preset(&self, name: &str) -> Option<Preset> {
        let mine = self.user_presets.iter().find(|p| p.name.eq_ignore_ascii_case(name)).cloned();
        mine.or_else(|| builtin_presets().into_iter().find(|p| p.name.eq_ignore_ascii_case(name)))
    }

    /// Whether the lights show this preset right now.
    pub fn preset_active(&self, p: &Preset) -> bool {
        match (&p.look, &self.running) {
            (Look::Off, _) => self.all_off,
            _ if self.all_off => false,
            (Look::Effect { effect }, Running::Effect(f)) => effect == f,
            (Look::Static { color }, Running::Nothing) => {
                !self.devices.is_empty() && self.devices.iter().all(|d| d.state.colors.iter().all(|c| c == color))
            }
            _ => false,
        }
    }

    /// Apply a preset to `targets` (device indices), or all devices if empty.
    pub fn apply_preset(&mut self, p: &Preset, targets: &[usize]) {
        // Everything off is the same as the "All off" button, so "Lights on" brings the look back.
        if p.look == Look::Off && (targets.is_empty() || targets.len() == self.devices.len()) {
            return self.set_all_off(true);
        }
        let targets: Vec<usize> = if targets.is_empty() { (0..self.devices.len()).collect() } else { targets.to_vec() };
        self.all_off = false;
        match &p.look {
            Look::Effect { effect } => {
                for (i, d) in self.devices.iter_mut().enumerate() {
                    d.excluded_from_effects = !targets.contains(&i);
                }
                self.set_effect(Some(effect.clone()));
            }
            look => {
                if targets.len() == self.devices.len() {
                    self.set_effect(None);
                }
                for &i in &targets {
                    let info = self.devices[i].info().clone();
                    let mut s = self.devices[i].state.clone();
                    match look {
                        Look::Static { color } => {
                            s.mode = info
                                .modes
                                .iter()
                                .position(|m| m.name.eq_ignore_ascii_case("static") && m.color_mode != ColorMode::None)
                                .or(info.direct_mode())
                                .unwrap_or(0);
                            s.set_all(*color);
                            if s.mode_colors.is_empty() {
                                s.mode_colors = vec![*color];
                            }
                            s.brightness = 100;
                        }
                        Look::Hardware { mode, color, speed } => {
                            if let Some(m) = info.mode_index(mode) {
                                s.mode = m;
                            }
                            s.set_all(*color);
                            s.mode_colors = vec![*color];
                            s.speed = *speed;
                        }
                        Look::Off => s = Self::off_state(&info, &s),
                        Look::Effect { .. } => unreachable!(),
                    }
                    s.fit_to(&info);
                    self.devices[i].state = s;
                    self.devices[i].excluded_from_effects = true;
                    self.write_state(i);
                }
            }
        }
        self.touch();
    }

    pub fn set_effect(&mut self, fx: Option<EffectConfig>) {
        if self.settings.last_effect != fx || !self.settings.last_reactive.is_empty() {
            self.settings.last_effect = fx.clone();
            self.settings.last_reactive.clear();
            self.save_settings();
        }
        self.reactive = None;
        self.canvas = None;
        // Starting something means the lights should be on.
        self.all_off &= fx.is_none();
        self.running = match fx {
            Some(f) => Running::Effect(f),
            None => {
                for d in &mut self.devices {
                    d.excluded_from_effects = false;
                }
                Running::Nothing
            }
        };
        // Reaches the devices the effect leaves out, too.
        for i in 0..self.devices.len() {
            self.write_state(i);
        }
        self.touch();
    }

    pub fn set_reactive(&mut self, r: Option<Reactive>) {
        self.canvas = None;
        self.running = if r.is_some() { Running::Reactive } else { Running::Nothing };
        self.settings.last_reactive = r.as_ref().map(|r| r.label().to_string()).unwrap_or_default();
        self.settings.last_effect = None;
        self.save_settings();
        if r.is_some() {
            self.all_off = false;
            // Reactive lighting drives every device, even ones a ticked-devices effect left out.
            self.devices.iter_mut().for_each(|d| d.excluded_from_effects = false);
        }
        self.reactive = r;
        for i in 0..self.devices.len() {
            self.write_state(i);
        }
        self.touch();
    }

    /// Start the reactive mode with this label again. Screen modes are left
    /// off: they would ask for screen access each time.
    pub fn resume_reactive(&mut self, label: &str) {
        let color = self.settings.recent_colors.first().copied().unwrap_or(Rgb::WHITE);
        let gain = self.settings.audio_gain;
        let r = match label {
            "Music spectrum" => Reactive::audio(AudioStyle::Spectrum, color, gain),
            "Music beat" => Reactive::audio(AudioStyle::BeatPulse, color, gain),
            "Temperature" => Reactive::temperature(self.settings.temperature.clone()),
            _ => return,
        };
        self.set_reactive(Some(r));
    }

    pub fn remember(&self) -> Remembered {
        Remembered {
            look: self.snapshot_profile(""),
            reactive: self.reactive.as_ref().map(|r| r.label().to_string()).unwrap_or_default(),
            profile: self.active_profile.clone(),
            all_off: self.all_off,
        }
    }

    pub fn put_back(&mut self, r: Remembered) {
        self.apply_look(&r.look);
        self.resume_reactive(&r.reactive);
        self.active_profile = r.profile.clone();
        self.settings.last_profile = r.profile;
        self.save_settings();
        if r.all_off {
            self.set_all_off(true);
        }
    }

    /// Render and send one frame of the running effect. Called by the effects thread.
    pub fn tick(&mut self) {
        // Save the look a second after the last change (coalesces slider drags).
        if self.generation != self.saved_gen {
            self.saved_gen = self.generation;
            self.save_due = Some(Instant::now() + Duration::from_secs(1));
        }
        if self.save_due.is_some_and(|t| Instant::now() >= t) {
            self.save_due = None;
            self.save_last_session();
        }
        for d in &mut self.devices {
            match d.ctrl.flush() {
                Ok(()) if d.flush_failed => {
                    d.flush_failed = false;
                    d.error = None;
                    self.generation += 1;
                }
                Ok(()) => {}
                // Retried every tick, so report it once.
                Err(e) if !d.flush_failed => {
                    log::warn!("{}: {e}", d.info().name);
                    d.flush_failed = true;
                    d.error = Some(e.to_string());
                    self.generation += 1;
                }
                Err(_) => {}
            }
        }
        if self.finder_on {
            return;
        }
        self.keepalive();
        for i in 0..self.devices.len() {
            if self.devices[i].dirty && !self.effect_drives(i) && self.devices[i].throttle.try_acquire() {
                self.send_state(i);
            }
        }
        if self.all_off || matches!(self.running, Running::Nothing) {
            return;
        }
        let synced = match &self.running {
            Running::Effect(f) => f.synced,
            _ => true,
        };
        if self.canvas.as_ref().is_none_or(|c| c.2 != synced) {
            let idx: Vec<usize> = (0..self.devices.len())
                .filter(|&i| !self.devices[i].excluded_from_effects && self.devices[i].info().direct_mode().is_some())
                .collect();
            let infos: Vec<DeviceInfo> = idx.iter().map(|&i| self.positioned(i)).collect();
            let refs: Vec<&DeviceInfo> = infos.iter().collect();
            self.canvas = Some((Canvas::build(&refs, synced), idx, synced));
        }
        let t = self.start.elapsed().as_secs_f64();
        let (canvas, idx, _) = self.canvas.as_ref().expect("canvas built above");
        self.frame_bufs.resize(idx.len(), Vec::new());
        match &self.running {
            Running::Effect(fx) => canvas.render(fx, t, &mut self.frame_bufs),
            Running::Reactive => {
                if let Some(r) = &self.reactive {
                    r.render(canvas, t, &mut self.frame_bufs);
                }
            }
            Running::Nothing => {}
        }
        let g = self.brightness as f32 / 100.0;
        let idx = idx.clone();
        for (k, &i) in idx.iter().enumerate() {
            let d = &mut self.devices[i];
            if !d.throttle.try_acquire() {
                continue;
            }
            let frame: Vec<Rgb> = self.frame_bufs[k].iter().map(|c| c.scale(g)).collect();
            match d.ctrl.set_leds(&frame) {
                Ok(()) => {
                    if d.error.take().is_some() {
                        self.generation += 1;
                    }
                }
                Err(e) => {
                    if d.error.is_none() {
                        log::warn!("{}: {e}", d.info().name);
                        self.generation += 1;
                    }
                    d.error = Some(e.to_string());
                }
            }
        }
    }

    /// Some controllers (Corsair Lighting Node) revert to their built-in
    /// rainbow if not refreshed; re-send their state every 10 s when idle.
    fn keepalive(&mut self) {
        if !matches!(self.running, Running::Nothing) {
            return;
        }
        for i in 0..self.devices.len() {
            if self.devices[i].info().driver == "Corsair Lighting Node"
                && self.devices[i].last_keepalive.elapsed() > Duration::from_secs(10)
            {
                self.devices[i].last_keepalive = Instant::now();
                self.write_state(i);
            }
        }
    }

    fn positioned(&self, i: usize) -> DeviceInfo {
        let mut info = self.devices[i].info().clone();
        if let Some(p) = self.settings.positions.iter().find(|p| p.device == info.id) {
            info.physical_x = p.x;
            info.physical_y = p.y;
        }
        info
    }

    pub fn last_frame(&self, i: usize) -> Option<&[Rgb]> {
        let (_, idx, _) = self.canvas.as_ref()?;
        let k = idx.iter().position(|&x| x == i)?;
        self.frame_bufs.get(k).map(|v| v.as_slice())
    }

    // ------------------------------------------------------------------
    // Profiles
    // ------------------------------------------------------------------

    pub fn snapshot_profile(&self, name: &str) -> Profile {
        let mut p = Profile::new(name);
        for d in &self.devices {
            p.devices.insert(d.info().id.clone(), d.state.clone());
        }
        p.effect = match &self.running {
            Running::Effect(f) => Some(f.clone()),
            _ => None,
        };
        p.brightness = self.brightness;
        p
    }

    /// A name whose file doesn't belong to another profile ("Gaming!" and "Gaming" share Gaming.toml).
    fn free_profile_name(&self, want: &str, except: Option<&str>) -> String {
        use umbrella_core::config::file_stem;
        let clash =
            |n: &str| self.profiles.iter().any(|p| Some(p.name.as_str()) != except && p.name != n && file_stem(&p.name) == file_stem(n));
        let base = want.trim();
        let base = if base.is_empty() { "Untitled" } else { base };
        if !clash(base) {
            return base.to_string();
        }
        (2..).map(|i| format!("{base} {i}")).find(|n| !clash(n)).expect("infinite iterator")
    }

    pub fn save_profile(&mut self, name: &str) -> Result<(), String> {
        let name = &self.free_profile_name(name, None);
        let mut p = self.snapshot_profile(name);
        if self.all_off {
            // Save what is on show: dark lights.
            p.effect = None;
            for d in &self.devices {
                p.devices.insert(d.info().id.clone(), Self::off_state(d.info(), &d.state));
            }
        }
        self.store.save_profile(&p).map_err(|e| e.to_string())?;
        self.profiles.retain(|x| x.name != p.name);
        self.profiles.push(p);
        self.profiles.sort_by_key(|p| p.name.to_lowercase());
        self.active_profile = Some(name.to_string());
        self.settings.last_profile = Some(name.to_string());
        let _ = self.store.save_settings(&self.settings);
        self.touch();
        Ok(())
    }

    /// Write the current look to last-session.toml. Devices not present this run keep their saved state.
    pub fn save_last_session(&mut self) {
        let snap = self.snapshot_profile("Last session");
        self.last_session.devices.extend(snap.devices);
        self.last_session.effect = snap.effect;
        self.last_session.brightness = snap.brightness;
        // Several paths clear all_off directly, so sync the setting here.
        if self.settings.all_off != self.all_off {
            self.settings.all_off = self.all_off;
            let _ = self.store.save_settings(&self.settings);
        }
        if let Err(e) = self.store.save_last_session(&self.last_session) {
            log::warn!("could not save the last session: {e}");
        }
    }

    /// Send every device's look again, for lights that reset themselves shortly after boot.
    pub fn reapply(&mut self) {
        (0..self.devices.len()).for_each(|i| self.write_state(i));
    }

    /// Put back the look saved by `save_last_session`, including "All lights off".
    pub fn restore_last_session(&mut self) {
        if !self.last_session.devices.is_empty() {
            let p = self.last_session.clone();
            self.apply_look(&p);
        }
        if self.settings.all_off {
            self.set_all_off(true);
        }
    }

    /// Apply a profile. Returns how long it took (target: under 200 ms).
    pub fn apply_profile(&mut self, name: &str) -> Result<Duration, String> {
        let t0 = Instant::now();
        let p = self
            .profiles
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(name))
            .cloned()
            .ok_or_else(|| format!("no profile named '{name}'"))?;
        self.apply_look(&p);
        self.active_profile = Some(p.name.clone());
        self.settings.last_profile = Some(p.name.clone());
        let _ = self.store.save_settings(&self.settings);
        self.touch();
        Ok(t0.elapsed())
    }

    /// Device states, brightness and effect of `p`, without making it the active profile.
    fn apply_look(&mut self, p: &Profile) {
        self.all_off = false;
        self.brightness = p.brightness;
        // Otherwise the next start would bring back an effect this look replaced.
        self.settings.last_effect = p.effect.clone();
        self.settings.last_reactive.clear();
        self.reactive = None;
        self.canvas = None;
        self.running = match &p.effect {
            Some(f) => Running::Effect(f.clone()),
            None => Running::Nothing,
        };
        for (id, s) in &p.devices {
            if let Some(i) = self.devices.iter().position(|d| &d.info().id == id) {
                let mut s = s.clone();
                s.fit_to(self.devices[i].info());
                self.devices[i].state = s;
            }
        }
        for i in 0..self.devices.len() {
            self.devices[i].excluded_from_effects = false;
            self.write_state(i);
        }
        self.touch();
    }

    pub fn delete_profile(&mut self, name: &str) -> Result<(), String> {
        self.store.delete_profile(name).map_err(|e| e.to_string())?;
        self.profiles.retain(|p| p.name != name);
        if self.active_profile.as_deref() == Some(name) {
            self.active_profile = None;
        }
        // Rules naming a deleted profile would fail silently forever.
        self.settings.process_rules.retain(|r| r.profile != name);
        self.settings.schedule.retain(|r| r.profile != name);
        if self.settings.last_profile.as_deref() == Some(name) {
            self.settings.last_profile = None;
        }
        let _ = self.store.save_settings(&self.settings);
        self.touch();
        Ok(())
    }

    /// Undo `delete_profile`, with the rules that went with it.
    pub fn restore_profile(&mut self, p: Profile, rules: Vec<ProcessRule>, schedule: Vec<ScheduleRule>) -> Result<(), String> {
        self.store.save_profile(&p).map_err(|e| e.to_string())?;
        self.settings.process_rules = rules;
        self.settings.schedule = schedule;
        self.profiles.push(p);
        self.profiles.sort_by_key(|p| p.name.to_lowercase());
        self.save_settings();
        Ok(())
    }

    pub fn rename_profile(&mut self, old: &str, new: &str) -> Result<(), String> {
        let names: Vec<String> = self.profiles.iter().filter(|p| p.name != old).map(|p| p.name.clone()).collect();
        let new = umbrella_core::profile::unique_name(new, &names);
        let new = self.free_profile_name(&new, Some(old));
        let mut p = self.profiles.iter().find(|p| p.name == old).cloned().ok_or("no such profile")?;
        p.name = new.clone();
        self.store.save_profile(&p).map_err(|e| e.to_string())?;
        // Same file stem means save_profile just overwrote the old file: deleting would lose it.
        if umbrella_core::config::file_stem(old) != umbrella_core::config::file_stem(&new) {
            self.store.delete_profile(old).map_err(|e| e.to_string())?;
        }
        for r in &mut self.settings.process_rules {
            if r.profile == old {
                r.profile = new.clone();
            }
        }
        for r in &mut self.settings.schedule {
            if r.profile == old {
                r.profile = new.clone();
            }
        }
        if self.settings.last_profile.as_deref() == Some(old) {
            self.settings.last_profile = Some(new.clone());
        }
        let _ = self.store.save_settings(&self.settings);
        self.profiles.retain(|x| x.name != old);
        self.profiles.push(p);
        self.profiles.sort_by_key(|p| p.name.to_lowercase());
        if self.active_profile.as_deref() == Some(old) {
            self.active_profile = Some(new);
        }
        self.touch();
        Ok(())
    }

    // ------------------------------------------------------------------
    // Presets
    // ------------------------------------------------------------------

    fn save_presets(&mut self) -> Result<(), String> {
        self.store.save_presets(&self.user_presets).map_err(|e| e.to_string())?;
        self.touch();
        Ok(())
    }

    pub fn add_preset(&mut self, name: &str, look: Look) -> Result<String, String> {
        let names: Vec<String> = self.all_presets().into_iter().map(|p| p.name).collect();
        let name = umbrella_core::profile::unique_name(name, &names);
        self.user_presets.push(Preset { name: name.clone(), look, builtin: false });
        self.save_presets()?;
        Ok(name)
    }

    pub fn duplicate_preset(&mut self, name: &str) -> Result<String, String> {
        let p = self.find_preset(name).ok_or("no such preset")?;
        self.add_preset(&format!("{} copy", p.name), p.look)
    }

    pub fn rename_preset(&mut self, old: &str, new: &str) -> Result<(), String> {
        let names: Vec<String> = self.all_presets().into_iter().map(|p| p.name).filter(|n| n != old).collect();
        let new = umbrella_core::profile::unique_name(new, &names);
        let p = self.user_presets.iter_mut().find(|p| p.name == old).ok_or("built-in presets can't be renamed; duplicate it first")?;
        p.name = new;
        self.save_presets()
    }

    pub fn delete_preset(&mut self, name: &str) -> Result<(), String> {
        let before = self.user_presets.len();
        self.user_presets.retain(|p| p.name != name);
        if before == self.user_presets.len() {
            return Err("built-in presets can't be deleted".into());
        }
        self.save_presets()
    }

    pub fn save_to_device(&mut self, i: usize) -> Result<(), String> {
        if i < self.devices.len() && self.devices[i].dirty {
            self.devices[i].throttle.acquire_blocking();
            self.send_state(i);
        }
        let d = self.devices.get_mut(i).ok_or("no such device")?;
        d.ctrl.save_to_device().map_err(|e| format!("{}: {e}", d.info().name))
    }

    pub fn save_settings(&mut self) {
        if let Err(e) = self.store.save_settings(&self.settings) {
            self.note(NoteLevel::Warning, format!("Could not save settings: {e}"));
        }
        self.touch();
    }

    pub fn config_dir(&self) -> PathBuf {
        self.store.dir().to_path_buf()
    }
}

/// One-shot commands exit right after a change; nothing may be left unsent.
impl Drop for Manager {
    fn drop(&mut self) {
        self.close();
    }
}

/// Settings helpers that live in the app (RAM kits are an app concern).
pub trait RamSettings {
    fn ram_modules(&self) -> Vec<(String, u32, u8)>;
}

impl RamSettings for Settings {
    fn ram_modules(&self) -> Vec<(String, u32, u8)> {
        self.ram_kits.iter().map(|k| (k.controller.clone(), k.bus, k.address)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mgr() -> (tempfile::TempDir, Manager) {
        let t = tempfile::tempdir().unwrap();
        let mut m = Manager::new(ConfigStore::new(t.path()), true);
        m.scan();
        (t, m)
    }

    #[test]
    fn colour_change_on_shared_controller_does_not_block() {
        let (_t, mut m) = mgr();
        let key = m.finder_of(m.devices.iter().position(|d| d.info().id == "mock:mb").unwrap()).unwrap().0;
        m.set_slot_role(&key, 3, 1, "Fans");
        let p = |c| Preset { name: String::new(), look: Look::Static { color: c }, builtin: false };
        let t = Instant::now();
        m.apply_preset(&p(Rgb::new(255, 0, 0)), &[]);
        m.apply_preset(&p(Rgb::new(0, 0, 255)), &[]);
        // Before: each extra view on the controller slept out a 20 ms gap.
        assert!(t.elapsed() < Duration::from_millis(15), "{:?}", t.elapsed());
    }

    #[test]
    fn setting_every_device_by_hand_ends_the_effect() {
        let (_t, mut m) = mgr();
        m.set_effect(Some(EffectConfig::new(umbrella_core::EffectKind::Wave)));
        for i in 0..m.devices.len() {
            assert!(matches!(m.running, Running::Effect(_)));
            m.set_led_colors(i, &[], Rgb::new(0, 0, 255));
        }
        assert!(matches!(m.running, Running::Nothing));
        assert!(m.settings.last_effect.is_none(), "must not come back at the next start");
        assert!(m.devices.iter().all(|d| d.state.colors.iter().all(|c| *c == Rgb::new(0, 0, 255))));
    }

    #[test]
    fn last_session_survives_restart() {
        let (t, mut m) = mgr();
        let red = Rgb::new(255, 0, 0);
        m.apply_preset(&Preset { name: String::new(), look: Look::Static { color: red }, builtin: false }, &[]);
        m.set_brightness(40);
        m.set_all_off(true);
        m.save_last_session();
        drop(m);
        let mut m = Manager::new(ConfigStore::new(t.path()), true);
        m.scan();
        m.restore_last_session();
        assert_eq!(m.brightness, 40);
        assert!(m.all_off);
        assert!(m.devices.iter().all(|d| d.state.colors.iter().all(|&c| c == red)));
    }

    #[test]
    fn fan_views_show_the_same_unsynced_frame() {
        let (_t, mut m) = mgr();
        let mb = m.devices.iter().position(|d| d.info().id == "mock:mb").unwrap();
        let key = m.finder_of(mb).unwrap().0;
        m.set_slot_role(&key, 5, 1, "");
        m.set_slot_role(&key, 6, 1, "");
        m.set_effect(Some(EffectConfig { synced: false, ..EffectConfig::new(umbrella_core::EffectKind::Rainbow) }));
        m.tick();
        let frame = |id: &str| m.last_frame(m.device_index(id).unwrap()).unwrap().to_vec();
        assert_eq!(frame("mock:mb:slot6"), frame("mock:mb:slot7"));
    }

    #[test]
    fn slot_roles_split_fans_and_delete() {
        let (_t, mut m) = mgr();
        let mb = m.devices.iter().position(|d| d.info().id == "mock:mb").unwrap();
        let (key, n) = m.finder_of(mb).unwrap();
        assert_eq!(n, 8);
        m.finder_show(&key, Some(2));
        assert!(m.finder_on);
        m.finder_end(&key, Some(&[3, 5]));
        assert!(!m.finder_on);
        let fans: Vec<String> =
            m.devices.iter().filter(|d| d.info().id.starts_with("mock:mb:slot")).map(|d| d.info().name.clone()).collect();
        assert_eq!(fans, ["Fans 1", "Fans 2"]);
        m.set_slot_role(&key, 3, 1, "Front fans");
        m.set_slot_role(&key, 0, 2, "");
        assert_eq!(m.slot_roles(&key, n)[..4], [(2, String::new()), (0, String::new()), (0, String::new()), (1, "Front fans".into())]);
        let board = m.devices.iter().find(|d| d.info().id == "mock:mb").unwrap();
        assert_eq!(board.info().zones.len(), 5);
        // Roles survive a restart.
        assert_eq!(m.settings.slot_roles.len(), 3);
    }

    #[test]
    fn mock_scan_and_profile_switch_is_fast() {
        let (_t, mut m) = mgr();
        assert!(m.devices.len() >= 7);
        let red = builtin_presets().into_iter().find(|p| p.name == "Static White").unwrap();
        m.apply_preset(&red, &[]);
        m.save_profile("White").unwrap();
        m.apply_preset(&builtin_presets().into_iter().find(|p| p.name == "Off").unwrap(), &[]);
        m.save_profile("Dark").unwrap();
        let took = m.apply_profile("White").unwrap();
        assert!(took < Duration::from_millis(200), "profile switch took {took:?}");
        assert_eq!(m.devices[1].state.colors[0], Rgb::WHITE);
        assert!(m.apply_profile("nope").is_err());
    }

    #[test]
    fn effects_render_frames() {
        let (_t, mut m) = mgr();
        let rainbow = builtin_presets().into_iter().find(|p| p.name == "Rainbow Wave").unwrap();
        m.apply_preset(&rainbow, &[]);
        for _ in 0..3 {
            m.tick();
        }
        assert!(m.last_frame(1).is_some());
        m.set_effect(None);
        assert_eq!(m.running, Running::Nothing);
    }

    #[test]
    fn write_failures_are_contained() {
        let (_t, mut m) = mgr();
        // Make one device fail and check the others still work.
        let bad = umbrella_drivers::mock::MockDevice::new(m.devices[1].info().clone());
        let mut bad = bad;
        bad.fail_writes = true;
        m.devices[1] = Managed::new(Box::new(bad));
        m.set_all_off(false);
        assert!(m.devices[1].error.is_some());
        assert!(m.devices[2].error.is_none());
    }

    #[test]
    fn global_brightness_scales_colours() {
        let (_t, mut m) = mgr();
        let i = 1;
        let mut s = m.devices[i].state.clone();
        s.mode = 0; // Direct, no brightness control
        s.set_all(Rgb::WHITE);
        m.set_state(i, s.clone());
        m.brightness = 50;
        let e = m.effective(&m.devices[i], &s);
        assert_eq!(e.colors[0], Rgb::new(128, 128, 128));
    }

    #[test]
    fn all_off_stays_off_until_something_is_started() {
        let (_t, mut m) = mgr();
        m.set_effect(Some(EffectConfig::new(umbrella_core::EffectKind::Wave)));
        m.set_all_off(true);
        // Stopping an effect or finding devices again must not light anything.
        m.set_effect(None);
        m.rescan();
        assert!(m.all_off);
        m.set_effect(Some(EffectConfig::new(umbrella_core::EffectKind::Wave)));
        assert!(!m.all_off);
    }

    #[test]
    fn off_preset_keeps_the_look_for_later() {
        let (_t, mut m) = mgr();
        m.apply_preset(&m.find_preset("Emerald").unwrap(), &[]);
        assert!(m.preset_active(&m.find_preset("Emerald").unwrap()));
        let look = m.devices[1].state.clone();
        m.apply_preset(&m.find_preset("Off").unwrap(), &[]);
        assert!(m.all_off);
        m.set_all_off(false);
        assert_eq!(m.devices[1].state, look);
    }

    #[test]
    fn rescan_keeps_looks_and_brings_back_replugged_devices() {
        let (_t, mut m) = mgr();
        m.apply_preset(&m.find_preset("Violet").unwrap(), &[]);
        m.save_last_session();
        let look = m.devices[1].state.clone();
        m.devices.remove(1);
        m.rescan();
        assert_eq!(m.devices[1].state, look);
        assert_eq!(m.devices[2].state.colors[0], look.colors[0]);
    }

    #[test]
    fn profile_replaces_the_effect_for_the_next_start() {
        let (_t, mut m) = mgr();
        m.save_profile("Still").unwrap();
        m.set_effect(Some(EffectConfig::new(umbrella_core::EffectKind::Fire)));
        m.apply_profile("Still").unwrap();
        assert_eq!(m.store.load_settings().unwrap().last_effect, None);
    }

    #[test]
    fn busy_and_failing_devices_get_the_state_later() {
        let (_t, mut m) = mgr();
        let mut info = m.devices[1].info().clone();
        info.min_write_interval_ms = 30;
        m.devices[1] = Managed::new(Box::new(umbrella_drivers::mock::MockDevice::new(info.clone())));
        let t = Instant::now();
        for v in [10, 200, 90] {
            m.set_led_colors(1, &[], Rgb::new(v, 0, 0));
        }
        assert!(t.elapsed() < Duration::from_millis(20), "waited for the device");
        assert!(m.devices[1].dirty);
        std::thread::sleep(Duration::from_millis(35));
        m.tick();
        assert!(!m.devices[1].dirty);

        info.min_write_interval_ms = 0;
        let mut bad = umbrella_drivers::mock::MockDevice::new(info);
        bad.fail_writes = true;
        m.devices[1] = Managed::new(Box::new(bad));
        m.write_state(1);
        assert!(m.devices[1].dirty);
        m.tick();
        m.tick();
        assert!(!m.devices[1].dirty, "gives up after three tries");
    }

    #[test]
    fn preset_crud() {
        let (_t, mut m) = mgr();
        let n = m.add_preset("Mine", Look::Static { color: Rgb::BLUE }).unwrap();
        assert_eq!(n, "Mine");
        let d = m.duplicate_preset("Ocean").unwrap();
        assert_eq!(d, "Ocean copy");
        m.rename_preset("Mine", "Ours").unwrap();
        assert!(m.rename_preset("Ocean", "x").is_err());
        m.delete_preset("Ours").unwrap();
        assert!(m.delete_preset("Off").is_err());
        assert_eq!(m.user_presets.len(), 1);
    }
}
