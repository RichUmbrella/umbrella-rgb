// SPDX-License-Identifier: GPL-2.0-or-later
//! Settings and on-disk storage in `~/.config/umbrella-rgb/` (TOML).
//! All writes are atomic: temp file, fsync, rename, fsync directory.

use crate::color::Rgb;
use crate::profile::{Preset, Profile};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("could not access {path}: {source}")]
    Io { path: PathBuf, source: std::io::Error },
    #[error("{path} is not valid: {source}")]
    Parse { path: PathBuf, source: toml::de::Error },
    #[error("could not encode settings: {0}")]
    Encode(#[from] toml::ser::Error),
}

fn io_err(path: &Path) -> impl FnOnce(std::io::Error) -> ConfigError + '_ {
    move |source| ConfigError::Io { path: path.to_path_buf(), source }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    #[default]
    Dark,
    Light,
}

/// Switch to `profile` while a process named `process` runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessRule {
    pub process: String,
    pub profile: String,
}

/// Switch to `profile` at `time` ("HH:MM", local) on the given weekdays
/// (0 = Monday). An empty list means every day.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleRule {
    pub time: String,
    pub profile: String,
    #[serde(default)]
    pub weekdays: Vec<u8>,
}

impl ScheduleRule {
    /// Minutes after midnight, if `time` is valid.
    pub fn minutes(&self) -> Option<u32> {
        let (h, m) = self.time.split_once(':')?;
        let (h, m): (u32, u32) = (h.trim().parse().ok()?, m.trim().parse().ok()?);
        (h < 24 && m < 60).then_some(h * 60 + m)
    }

    pub fn applies_on(&self, weekday: u8) -> bool {
        self.weekdays.is_empty() || self.weekdays.contains(&weekday)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TemperatureConfig {
    /// hwmon sensor label or path, e.g. "k10temp/Tctl" or "amdgpu/edge".
    pub sensor: String,
    pub low_c: f32,
    pub high_c: f32,
    pub cold: Rgb,
    pub hot: Rgb,
}

impl Default for TemperatureConfig {
    fn default() -> Self {
        TemperatureConfig { sensor: String::new(), low_c: 35.0, high_c: 80.0, cold: Rgb::new(0, 120, 255), hot: Rgb::new(255, 0, 0) }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: Theme,
    pub fps: u32,
    pub start_on_login: bool,
    pub minimize_to_tray: bool,
    pub sound_effects: bool,
    pub tour_done: bool,
    pub openrgb_enabled: bool,
    pub openrgb_host: String,
    pub openrgb_port: u16,
    /// RAM on SMBus can be bricked by a wrong write; off until the user opts in.
    pub smbus_ram_enabled: bool,
    pub restore_on_start: bool,
    pub last_profile: Option<String>,
    pub process_rules: Vec<ProcessRule>,
    pub schedule: Vec<ScheduleRule>,
    pub temperature: TemperatureConfig,
    pub recent_colors: Vec<Rgb>,
    pub swatches: Vec<Rgb>,
    /// Device ids the user grouped together.
    pub groups: Vec<DeviceGroup>,
    /// Canvas positions the user set for synced effects, by device id.
    pub positions: Vec<DevicePosition>,
    /// What each lighting slot of a multi-slot controller is (fans, deleted).
    pub slot_roles: Vec<SlotRole>,
    /// Memory kits the user confirmed (needed before any RAM write).
    pub ram_kits: Vec<RamKit>,
    /// Sensitivity of the audio visualiser (1.0 = default).
    pub audio_gain: f32,
    /// What was running when the app last changed it, resumed at start.
    pub last_effect: Option<crate::EffectConfig>,
    /// Running reactive mode by label ("Music spectrum", "Temperature"...), or empty.
    pub last_reactive: String,
    /// "All lights off" was on when the app last changed it.
    pub all_off: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RamKit {
    /// `ene_dram`, `corsair_vengeance` or `kingston_fury`.
    pub controller: String,
    /// I2C adapter number of the motherboard SMBus.
    pub bus: u32,
    pub address: u8,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeviceGroup {
    pub name: String,
    pub devices: Vec<String>,
}

/// A lighting slot the user marked: a named fan, or deleted (hidden and off).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SlotRole {
    /// The controller's match key.
    pub device: String,
    /// 0-based slot.
    pub slot: usize,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub hidden: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DevicePosition {
    pub device: String,
    pub x: f32,
    pub y: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            theme: Theme::Dark,
            fps: 30,
            start_on_login: false,
            minimize_to_tray: true,
            sound_effects: true,
            tour_done: false,
            openrgb_enabled: true,
            openrgb_host: "127.0.0.1".into(),
            openrgb_port: 6742,
            smbus_ram_enabled: false,
            restore_on_start: true,
            last_profile: None,
            process_rules: Vec::new(),
            schedule: Vec::new(),
            temperature: TemperatureConfig::default(),
            recent_colors: Vec::new(),
            swatches: vec![
                // Leads with the logo's canopy colours.
                Rgb::WHITE,
                Rgb::new(239, 90, 95),
                Rgb::new(47, 191, 127),
                Rgb::new(74, 134, 247),
                Rgb::new(255, 150, 40),
                Rgb::new(255, 214, 64),
                Rgb::new(48, 208, 232),
                Rgb::new(168, 92, 255),
            ],
            groups: Vec::new(),
            positions: Vec::new(),
            slot_roles: Vec::new(),
            ram_kits: Vec::new(),
            audio_gain: 1.0,
            last_effect: None,
            last_reactive: String::new(),
            all_off: false,
        }
    }
}

impl Settings {
    /// Remember a colour as recently used (most recent first, max 12).
    pub fn push_recent(&mut self, c: Rgb) {
        self.recent_colors.retain(|x| *x != c);
        self.recent_colors.insert(0, c);
        self.recent_colors.truncate(12);
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct PresetFile {
    #[serde(default)]
    preset: Vec<Preset>,
}

/// Everything, in one file, for settings import/export.
#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct Bundle {
    pub format: u32,
    pub settings: Settings,
    #[serde(default)]
    pub presets: Vec<Preset>,
    #[serde(default)]
    pub profiles: Vec<Profile>,
}

pub struct ConfigStore {
    dir: PathBuf,
}

impl ConfigStore {
    /// `$XDG_CONFIG_HOME/umbrella-rgb`, falling back to `~/.config/umbrella-rgb`.
    pub fn default_dir() -> PathBuf {
        if let Some(x) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
            return PathBuf::from(x).join("umbrella-rgb");
        }
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
        home.join(".config").join("umbrella-rgb")
    }

    pub fn new(dir: impl Into<PathBuf>) -> Self {
        ConfigStore { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn profiles_dir(&self) -> PathBuf {
        self.dir.join("profiles")
    }

    pub fn load_settings(&self) -> Result<Settings, ConfigError> {
        read_toml(&self.dir.join("settings.toml")).map(Option::unwrap_or_default)
    }

    pub fn save_settings(&self, s: &Settings) -> Result<(), ConfigError> {
        atomic_write(&self.dir.join("settings.toml"), toml::to_string_pretty(s)?.as_bytes())
    }

    /// The look the app last showed (device states, brightness, effect), restored at start.
    pub fn load_last_session(&self) -> Result<Option<Profile>, ConfigError> {
        read_toml(&self.dir.join("last-session.toml"))
    }

    pub fn save_last_session(&self, p: &Profile) -> Result<(), ConfigError> {
        atomic_write(&self.dir.join("last-session.toml"), toml::to_string_pretty(p)?.as_bytes())
    }

    /// User presets only (built-ins come from `builtin_presets()`).
    pub fn load_presets(&self) -> Result<Vec<Preset>, ConfigError> {
        let f: Option<PresetFile> = read_toml(&self.dir.join("presets.toml"))?;
        Ok(f.unwrap_or_default().preset.into_iter().filter(|p| !p.builtin).collect())
    }

    pub fn save_presets(&self, presets: &[Preset]) -> Result<(), ConfigError> {
        let f = PresetFile { preset: presets.iter().filter(|p| !p.builtin).cloned().collect() };
        atomic_write(&self.dir.join("presets.toml"), toml::to_string_pretty(&f)?.as_bytes())
    }

    pub fn profile_path(&self, name: &str) -> PathBuf {
        self.profiles_dir().join(format!("{}.toml", file_stem(name)))
    }

    pub fn list_profiles(&self) -> Result<Vec<Profile>, ConfigError> {
        let dir = self.profiles_dir();
        let rd = match fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(io_err(&dir)(e)),
        };
        let mut out = Vec::new();
        for entry in rd.flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) != Some("toml") {
                continue;
            }
            match read_toml::<Profile>(&p) {
                Ok(Some(prof)) => out.push(prof),
                Ok(None) => {}
                // A broken profile must not stop the others from loading.
                Err(e) => log::warn!("skipping profile: {e}"),
            }
        }
        out.sort_by_key(|p| p.name.to_lowercase());
        Ok(out)
    }

    pub fn load_profile(&self, name: &str) -> Result<Option<Profile>, ConfigError> {
        read_toml(&self.profile_path(name))
    }

    pub fn save_profile(&self, p: &Profile) -> Result<(), ConfigError> {
        atomic_write(&self.profile_path(&p.name), toml::to_string_pretty(p)?.as_bytes())
    }

    pub fn delete_profile(&self, name: &str) -> Result<(), ConfigError> {
        let p = self.profile_path(name);
        match fs::remove_file(&p) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(io_err(&p)(e)),
        }
    }

    pub fn export_bundle(&self, path: &Path) -> Result<(), ConfigError> {
        let b = Bundle { format: 1, settings: self.load_settings()?, presets: self.load_presets()?, profiles: self.list_profiles()? };
        atomic_write(path, toml::to_string_pretty(&b)?.as_bytes())
    }

    /// Import a bundle, replacing settings and adding/replacing presets and profiles.
    pub fn import_bundle(&self, path: &Path) -> Result<Bundle, ConfigError> {
        let mut b: Bundle = read_toml(path)?.ok_or_else(|| io_err(path)(std::io::Error::from(std::io::ErrorKind::NotFound)))?;
        // RAM settings describe this PC's memory bus; a file from another machine could send the
        // wrong protocol to whatever answers at that address, so they are never imported.
        let cur = self.load_settings()?;
        b.settings.smbus_ram_enabled = cur.smbus_ram_enabled;
        b.settings.ram_kits = cur.ram_kits;
        self.save_settings(&b.settings)?;
        let mut presets = self.load_presets()?;
        for p in &b.presets {
            presets.retain(|x| x.name != p.name);
            presets.push(p.clone());
        }
        self.save_presets(&presets)?;
        for p in &b.profiles {
            self.save_profile(p)?;
        }
        Ok(b)
    }
}

/// Turn a profile name into a safe file stem.
pub fn file_stem(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let s = s.trim_matches('_').to_string();
    if s.is_empty() {
        "profile".into()
    } else {
        s
    }
}

fn read_toml<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<Option<T>, ConfigError> {
    match fs::read_to_string(path) {
        Ok(s) => toml::from_str(&s).map(Some).map_err(|source| ConfigError::Parse { path: path.into(), source }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io_err(path)(e)),
    }
}

/// Write `data` to `path` so that readers see either the old or the new file.
pub fn atomic_write(path: &Path, data: &[u8]) -> Result<(), ConfigError> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(dir).map_err(io_err(dir))?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let tmp = dir.join(format!(".{name}.tmp-{}", std::process::id()));
    {
        let mut f = fs::File::create(&tmp).map_err(io_err(&tmp))?;
        f.write_all(data).map_err(io_err(&tmp))?;
        f.sync_all().map_err(io_err(&tmp))?;
    }
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(io_err(path)(e));
    }
    if let Ok(d) = fs::File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::DeviceState;

    #[test]
    fn settings_round_trip_and_defaults() {
        let t = tempfile::tempdir().unwrap();
        let store = ConfigStore::new(t.path());
        assert_eq!(store.load_settings().unwrap(), Settings::default());
        let mut s = Settings { fps: 45, theme: Theme::Light, ..Default::default() };
        s.process_rules.push(ProcessRule { process: "steam".into(), profile: "Gaming".into() });
        store.save_settings(&s).unwrap();
        assert_eq!(store.load_settings().unwrap(), s);
        // Unknown keys and missing keys are tolerated.
        fs::write(t.path().join("settings.toml"), "fps = 20\nfuture_key = 1\n").unwrap();
        let s = store.load_settings().unwrap();
        assert_eq!(s.fps, 20);
        assert_eq!(s.openrgb_port, 6742);
    }

    #[test]
    fn profiles_crud() {
        let t = tempfile::tempdir().unwrap();
        let store = ConfigStore::new(t.path());
        let mut p = Profile::new("Night / Mode");
        p.devices.insert(
            "dev".into(),
            DeviceState { mode: 1, speed: 10, brightness: 20, direction_reverse: false, colors: vec![Rgb::RED], mode_colors: vec![] },
        );
        store.save_profile(&p).unwrap();
        assert!(store.profile_path("Night / Mode").ends_with("Night___Mode.toml"));
        assert_eq!(store.load_profile("Night / Mode").unwrap(), Some(p.clone()));
        assert_eq!(store.list_profiles().unwrap(), vec![p]);
        store.delete_profile("Night / Mode").unwrap();
        assert!(store.list_profiles().unwrap().is_empty());
        store.delete_profile("never existed").unwrap();
    }

    #[test]
    fn broken_profile_is_skipped() {
        let t = tempfile::tempdir().unwrap();
        let store = ConfigStore::new(t.path());
        store.save_profile(&Profile::new("Good")).unwrap();
        fs::write(t.path().join("profiles/bad.toml"), "this is = = not toml").unwrap();
        assert_eq!(store.list_profiles().unwrap().len(), 1);
    }

    #[test]
    fn atomic_write_leaves_no_temp_files() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("x.toml");
        atomic_write(&p, b"a = 1").unwrap();
        atomic_write(&p, b"a = 2").unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "a = 2");
        let names: Vec<_> = fs::read_dir(t.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names.len(), 1);
    }

    #[test]
    fn export_import() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let sa = ConfigStore::new(a.path());
        sa.save_settings(&Settings { fps: 50, ..Default::default() }).unwrap();
        sa.save_profile(&Profile::new("P1")).unwrap();
        sa.save_presets(&[Preset { name: "Mine".into(), look: crate::profile::Look::Static { color: Rgb::BLUE }, builtin: false }])
            .unwrap();
        let file = a.path().join("export.toml");
        sa.export_bundle(&file).unwrap();
        let sb = ConfigStore::new(b.path());
        sb.import_bundle(&file).unwrap();
        assert_eq!(sb.load_settings().unwrap().fps, 50);
        assert_eq!(sb.list_profiles().unwrap().len(), 1);
        assert_eq!(sb.load_presets().unwrap()[0].name, "Mine");
    }

    #[test]
    fn schedule_parsing() {
        let r = ScheduleRule { time: "22:30".into(), profile: "Night".into(), weekdays: vec![] };
        assert_eq!(r.minutes(), Some(22 * 60 + 30));
        assert!(r.applies_on(3));
        let bad = ScheduleRule { time: "25:00".into(), profile: "x".into(), weekdays: vec![5] };
        assert_eq!(bad.minutes(), None);
        assert!(!bad.applies_on(1));
    }

    #[test]
    fn recent_colours() {
        let mut s = Settings::default();
        for i in 0..20u8 {
            s.push_recent(Rgb::new(i, 0, 0));
        }
        s.push_recent(Rgb::new(5, 0, 0));
        assert_eq!(s.recent_colors.len(), 12);
        assert_eq!(s.recent_colors[0], Rgb::new(5, 0, 0));
    }
}
