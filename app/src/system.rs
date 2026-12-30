// SPDX-License-Identifier: GPL-2.0-or-later
//! Desktop integration: start on login, automatic profile switching by
//! running program and time, and restoring the profile after suspend.

use crate::manager::{Manager, Remembered};
use parking_lot::Mutex;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

// ---------------- autostart ----------------

pub fn autostart_path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config"));
    base.join("autostart").join("umbrella-rgb.desktop")
}

/// The command that starts this app again: the AppImage if we run from one.
pub fn self_command() -> String {
    std::env::var("APPIMAGE")
        .ok()
        .or_else(|| std::env::current_exe().ok().map(|p| p.display().to_string()))
        .unwrap_or_else(|| "umbrella-rgb".into())
}

pub fn autostart_entry(exec: &str) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=Umbrella RGB\nComment=Restore your RGB lighting at login\nExec=\"{exec}\" --minimized\nIcon=umbrella-rgb\nTerminal=false\nX-GNOME-Autostart-enabled=true\n"
    )
}

pub fn set_autostart(on: bool) -> std::io::Result<()> {
    let p = autostart_path();
    if on {
        umbrella_core::config::atomic_write(&p, autostart_entry(&self_command()).as_bytes())
            .map_err(|e| std::io::Error::other(e.to_string()))
    } else {
        match std::fs::remove_file(&p) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

// ---------------- automation ----------------

/// Local time as (weekday 0 = Monday, minutes after midnight).
pub fn local_time() -> (u8, u32) {
    // SAFETY: localtime_r writes into our tm.
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        (((tm.tm_wday + 6) % 7) as u8, (tm.tm_hour * 60 + tm.tm_min) as u32)
    }
}

pub fn running_processes() -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir("/proc") {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().chars().all(|c| c.is_ascii_digit()) {
                if let Ok(c) = std::fs::read_to_string(e.path().join("comm")) {
                    out.push(c.trim().to_string());
                }
            }
        }
    }
    out
}

#[derive(Default)]
pub struct AutoState {
    /// Look to return to when the matched program exits.
    previous: Option<Remembered>,
    /// Rule that is currently in force.
    active_process: Option<String>,
    last_minute: Option<(u8, u32)>,
}

/// One automation step. Pure enough to test: takes processes and time.
pub fn automation_step(m: &mut Manager, st: &mut AutoState, procs: &[String], now: (u8, u32)) -> Option<String> {
    let mut switched = None;
    let hit = m
        .settings
        .process_rules
        .iter()
        .find(|r| {
            // The kernel cuts process names to 15 bytes, so longer rule names must be cut too.
            let want: Vec<u8> = r.process.to_lowercase().bytes().take(15).collect();
            procs.iter().any(|p| p.to_lowercase().as_bytes().starts_with(&want))
        })
        .cloned();
    match (&hit, &st.active_process) {
        // Also when one program hands over to another without a gap.
        (Some(r), active) if active.as_deref() != Some(r.process.as_str()) => {
            if active.is_none() {
                st.previous = Some(m.remember());
            }
            st.active_process = Some(r.process.clone());
            if m.apply_profile(&r.profile).is_ok() {
                switched = Some(r.profile.clone());
            }
        }
        (None, Some(_)) => {
            st.active_process = None;
            if let Some(p) = st.previous.take() {
                m.put_back(p);
                switched = Some(m.active_profile.clone().unwrap_or_else(|| "previous look".into()));
            }
        }
        _ => {}
    }
    // Schedules fire once, at their minute, unless a program rule is active.
    if st.last_minute != Some(now) {
        st.last_minute = Some(now);
        if st.active_process.is_none() {
            if let Some(r) = m.settings.schedule.iter().find(|r| r.minutes() == Some(now.1) && r.applies_on(now.0)).cloned() {
                if m.apply_profile(&r.profile).is_ok() {
                    switched = Some(r.profile);
                }
            }
        }
    }
    switched
}

pub fn spawn_automation(m: Arc<Mutex<Manager>>) {
    std::thread::Builder::new()
        .name("automation".into())
        .spawn(move || {
            let mut st = AutoState::default();
            loop {
                std::thread::sleep(Duration::from_secs(3));
                let procs = running_processes();
                let now = local_time();
                let mut g = m.lock();
                if let Some(p) = automation_step(&mut g, &mut st, &procs, now) {
                    log::info!("automation switched to profile '{p}'");
                }
            }
        })
        .expect("spawn automation thread");
}

/// Re-apply the current profile after resume (logind PrepareForSleep(false)).
pub fn spawn_resume_watcher(m: Arc<Mutex<Manager>>) {
    std::thread::Builder::new()
        .name("resume".into())
        .spawn(move || {
            let run = || -> zbus::Result<()> {
                let conn = zbus::blocking::Connection::system()?;
                let p = zbus::blocking::Proxy::new(
                    &conn,
                    "org.freedesktop.login1",
                    "/org/freedesktop/login1",
                    "org.freedesktop.login1.Manager",
                )?;
                for msg in p.receive_signal("PrepareForSleep")? {
                    let going_to_sleep: bool = msg.body().deserialize().unwrap_or(true);
                    if !going_to_sleep {
                        // Give USB devices a moment to come back.
                        std::thread::sleep(Duration::from_secs(2));
                        m.lock().rescan();
                        log::info!("restored lighting after resume");
                    }
                }
                Ok(())
            };
            if let Err(e) = run() {
                log::info!("resume watcher unavailable: {e}");
            }
        })
        .expect("spawn resume thread");
}

#[cfg(test)]
mod tests {
    use super::*;
    use umbrella_core::config::{ConfigStore, ProcessRule, ScheduleRule};

    #[test]
    fn process_and_schedule_switching() {
        let t = tempfile::tempdir().unwrap();
        let mut m = Manager::new(ConfigStore::new(t.path()), true);
        m.scan();
        m.save_profile("Desk").unwrap();
        m.save_profile("Game").unwrap();
        m.save_profile("Night").unwrap();
        m.apply_profile("Desk").unwrap();
        m.settings.process_rules.push(ProcessRule { process: "steam".into(), profile: "Game".into() });
        m.settings.schedule.push(ScheduleRule { time: "22:00".into(), profile: "Night".into(), weekdays: vec![] });
        let mut st = AutoState::default();
        assert_eq!(automation_step(&mut m, &mut st, &["bash".into()], (0, 600)), None);
        assert_eq!(automation_step(&mut m, &mut st, &["steam".into()], (0, 601)).as_deref(), Some("Game"));
        // Schedule does not override a running game.
        assert_eq!(automation_step(&mut m, &mut st, &["steam".into()], (0, 22 * 60)), None);
        assert_eq!(automation_step(&mut m, &mut st, &[], (0, 22 * 60 + 1)).as_deref(), Some("Desk"));
        // A look that was never saved as a profile comes back too, also after a second program.
        m.active_profile = None;
        m.set_all_off(true);
        m.settings.process_rules.push(ProcessRule { process: "a-very-long-program-name".into(), profile: "Night".into() });
        let mut st = AutoState::default();
        assert_eq!(automation_step(&mut m, &mut st, &["steam".into()], (0, 1)).as_deref(), Some("Game"));
        assert_eq!(automation_step(&mut m, &mut st, &["a-very-long-pro".into()], (0, 1)).as_deref(), Some("Night"));
        assert!(!m.all_off);
        assert!(automation_step(&mut m, &mut st, &[], (0, 1)).is_some());
        assert!(m.all_off && m.active_profile.is_none());
        let mut st = AutoState::default();
        assert_eq!(automation_step(&mut m, &mut st, &[], (2, 22 * 60)).as_deref(), Some("Night"));
        // Fires once per minute.
        assert_eq!(automation_step(&mut m, &mut st, &[], (2, 22 * 60)), None);
    }

    #[test]
    fn autostart_file() {
        let e = autostart_entry("/home/me/Umbrella RGB.AppImage");
        assert!(e.contains("Exec=\"/home/me/Umbrella RGB.AppImage\" --minimized"));
    }
}
