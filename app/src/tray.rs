// SPDX-License-Identifier: GPL-2.0-or-later
//! Tray icon (StatusNotifierItem) with quick profile switching.

use crate::manager::Manager;
use ksni::menu::{CheckmarkItem, RadioGroup, RadioItem, StandardItem, SubMenu};
use ksni::{MenuItem, Tray};
use parking_lot::Mutex;
use std::sync::Arc;

pub enum TrayAction {
    Show,
    Quit,
}

pub struct UmbrellaTray {
    pub m: Arc<Mutex<Manager>>,
    pub on_action: Arc<dyn Fn(TrayAction) + Send + Sync>,
}

impl Tray for UmbrellaTray {
    fn id(&self) -> String {
        "umbrella-rgb".into()
    }
    fn title(&self) -> String {
        "Umbrella RGB".into()
    }
    fn icon_name(&self) -> String {
        // Empty so hosts use the logo pixmaps below rather than a theme lookup that
        // can miss (AppImages install no theme icon).
        String::new()
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        // The logo, pre-rendered from app/ui/icons/logo.svg as raw RGBA
        // (magick -background none -density 600 logo.svg -resize NxN -depth 8 RGBA:tray-N.rgba).
        const SIZES: [(i32, &[u8]); 3] = [
            (22, include_bytes!("../assets/tray-22.rgba")),
            (32, include_bytes!("../assets/tray-32.rgba")),
            (64, include_bytes!("../assets/tray-64.rgba")),
        ];
        SIZES
            .iter()
            .map(|&(s, rgba)| ksni::Icon {
                width: s,
                height: s,
                // StatusNotifierItem wants ARGB32 in network byte order.
                data: rgba.chunks_exact(4).flat_map(|p| [p[3], p[0], p[1], p[2]]).collect(),
            })
            .collect()
    }
    fn activate(&mut self, _x: i32, _y: i32) {
        (self.on_action)(TrayAction::Show);
    }
    fn menu(&self) -> Vec<MenuItem<Self>> {
        let (profiles, active, off) = {
            let m = self.m.lock();
            (m.profiles.iter().map(|p| p.name.clone()).collect::<Vec<_>>(), m.active_profile.clone(), m.all_off)
        };
        let selected = active.as_ref().and_then(|a| profiles.iter().position(|p| p == a)).unwrap_or(usize::MAX);
        let names = profiles.clone();
        let mut items: Vec<MenuItem<Self>> = vec![StandardItem {
            label: "Open Umbrella RGB".into(),
            activate: Box::new(|t: &mut Self| (t.on_action)(TrayAction::Show)),
            ..Default::default()
        }
        .into()];
        if !profiles.is_empty() {
            items.push(
                SubMenu {
                    label: "Profile".into(),
                    submenu: vec![RadioGroup {
                        selected,
                        select: Box::new(move |t: &mut Self, i| {
                            if let Some(n) = names.get(i) {
                                let _ = t.m.lock().apply_profile(n);
                            }
                        }),
                        options: profiles.iter().map(|p| RadioItem { label: p.clone(), ..Default::default() }).collect(),
                    }
                    .into()],
                    ..Default::default()
                }
                .into(),
            );
        }
        items.push(
            CheckmarkItem {
                label: "All lights off".into(),
                checked: off,
                activate: Box::new(|t: &mut Self| {
                    let mut m = t.m.lock();
                    let v = !m.all_off;
                    m.set_all_off(v);
                }),
                ..Default::default()
            }
            .into(),
        );
        items.push(MenuItem::Separator);
        items.push(
            StandardItem { label: "Quit".into(), activate: Box::new(|t: &mut Self| (t.on_action)(TrayAction::Quit)), ..Default::default() }
                .into(),
        );
        items
    }
}

pub fn spawn(m: Arc<Mutex<Manager>>, on_action: Arc<dyn Fn(TrayAction) + Send + Sync>) -> Option<ksni::blocking::Handle<UmbrellaTray>> {
    use ksni::blocking::TrayMethods;
    match (UmbrellaTray { m, on_action }).spawn() {
        Ok(h) => Some(h),
        Err(e) => {
            log::info!("no system tray available: {e}");
            None
        }
    }
}
