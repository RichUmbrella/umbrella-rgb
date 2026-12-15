// SPDX-License-Identifier: GPL-2.0-or-later
//! D-Bus service `org.umbrellargb.UmbrellaRGB` so other tools (and the CLI)
//! can drive a running instance.

use crate::manager::Manager;
use parking_lot::Mutex;
use std::sync::Arc;
use umbrella_core::Rgb;

pub const NAME: &str = "org.umbrellargb.UmbrellaRGB";
pub const PATH: &str = "/org/umbrellargb/UmbrellaRGB";

pub struct Service {
    pub m: Arc<Mutex<Manager>>,
    /// Brings the window forward (a second launch calls this).
    pub show: Arc<dyn Fn() + Send + Sync>,
}

fn fail(e: impl std::fmt::Display) -> zbus::fdo::Error {
    zbus::fdo::Error::Failed(e.to_string())
}

#[zbus::interface(name = "org.umbrellargb.UmbrellaRGB")]
impl Service {
    /// Devices as (id, name, type, error).
    fn list(&self) -> Vec<(String, String, String, String)> {
        let m = self.m.lock();
        m.devices
            .iter()
            .map(|d| (d.info().id.clone(), d.info().name.clone(), d.info().kind.label().to_string(), d.error.clone().unwrap_or_default()))
            .collect()
    }

    fn list_profiles(&self) -> Vec<String> {
        self.m.lock().profiles.iter().map(|p| p.name.clone()).collect()
    }

    fn list_presets(&self) -> Vec<String> {
        self.m.lock().all_presets().into_iter().map(|p| p.name).collect()
    }

    fn apply_profile(&self, name: &str) -> zbus::fdo::Result<()> {
        self.m.lock().apply_profile(name).map(|_| ()).map_err(fail)
    }

    fn apply_preset(&self, name: &str) -> zbus::fdo::Result<()> {
        let mut m = self.m.lock();
        let p = m.all_presets().into_iter().find(|p| p.name.eq_ignore_ascii_case(name)).ok_or_else(|| fail("no such preset"))?;
        m.apply_preset(&p, &[]);
        Ok(())
    }

    /// Set every LED of a device (id or name, or "all") to a hex colour.
    fn color(&self, device: &str, hex: &str) -> zbus::fdo::Result<()> {
        let c: Rgb = hex.parse().map_err(fail)?;
        let mut m = self.m.lock();
        if device.eq_ignore_ascii_case("all") {
            for i in 0..m.devices.len() {
                m.set_led_colors(i, &[], c);
            }
            return Ok(());
        }
        let i = m.device_index(device).ok_or_else(|| fail(format!("no device '{device}'")))?;
        m.set_led_colors(i, &[], c);
        Ok(())
    }

    fn show(&self) {
        (self.show)();
    }

    fn off(&self) {
        self.m.lock().set_all_off(true);
    }

    fn on(&self) {
        self.m.lock().set_all_off(false);
    }

    fn set_brightness(&self, percent: u8) {
        self.m.lock().set_brightness(percent);
    }

    #[zbus(property)]
    fn active_profile(&self) -> String {
        self.m.lock().active_profile.clone().unwrap_or_default()
    }
}

/// Claim the bus name. Fails if another instance already runs.
pub fn serve(m: Arc<Mutex<Manager>>, show: Arc<dyn Fn() + Send + Sync>) -> zbus::Result<zbus::blocking::Connection> {
    zbus::blocking::connection::Builder::session()?.name(NAME)?.serve_at(PATH, Service { m, show })?.build()
}

/// Client side for the CLI: talk to a running instance if there is one.
pub struct Remote {
    proxy: zbus::blocking::Proxy<'static>,
}

impl Remote {
    pub fn connect() -> Option<Remote> {
        let conn = zbus::blocking::Connection::session().ok()?;
        let dbus = zbus::blocking::fdo::DBusProxy::new(&conn).ok()?;
        let name = zbus::names::BusName::try_from(NAME).ok()?;
        if !dbus.name_has_owner(name).ok()? {
            return None;
        }
        let proxy = zbus::blocking::Proxy::new_owned(conn, NAME, PATH, NAME).ok()?;
        Some(Remote { proxy })
    }

    pub fn call<B, R>(&self, method: &str, body: &B) -> Result<R, String>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
        R: for<'d> zbus::zvariant::DynamicDeserialize<'d>,
    {
        self.proxy.call(method, body).map_err(|e| e.to_string())
    }
}
