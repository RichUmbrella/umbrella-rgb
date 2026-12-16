// SPDX-License-Identifier: GPL-2.0-or-later
//! Umbrella RGB: open source RGB lighting control for Linux.

mod dbus;
mod manager;
mod openrgb_backend;
mod permissions;
mod portal;
mod reactive;
mod sound;
mod system;
mod tray;
mod ui;

use clap::{Parser, Subcommand};
use manager::Manager;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use umbrella_core::config::{ConfigStore, RamKit};

#[derive(Parser)]
#[command(name = "umbrella-rgb", version, about = "Open source RGB lighting control for Linux")]
struct Cli {
    /// Use virtual devices instead of real hardware (for testing the UI).
    #[arg(long, global = true)]
    mock: bool,
    /// Start in the tray without opening the window.
    #[arg(long)]
    minimized: bool,
    /// Use a different configuration folder.
    #[arg(long, global = true)]
    config: Option<std::path::PathBuf>,
    /// More log output.
    #[arg(short, long, global = true)]
    verbose: bool,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// List devices.
    List,
    /// Apply a saved profile.
    Apply { profile: String },
    /// Set a device (name, id or "all") to one colour, e.g. `color all #ff8800`.
    Color { device: String, hex: String },
    /// Turn all lights off.
    Off,
    /// Turn lights back on.
    On,
    /// Apply a preset by name.
    Preset { name: String },
    /// List profiles.
    Profiles,
    /// List presets.
    Presets,
    /// Show graphics card PCI IDs and their I2C buses (no hardware access).
    GpuInfo,
    /// Read-only dump of Gigabyte GPU RGB controller registers.
    GpuDebug,
    /// Write a device report for a GitHub issue to standard output.
    Report,
    /// Print the udev rules the setup installs.
    UdevRules,
    /// Run the hardware access setup (or remove it with --undo).
    Setup {
        #[arg(long)]
        undo: bool,
    },
    /// Tell Umbrella RGB which memory kit is installed: CONTROLLER BUS ADDRESS,
    /// e.g. `ram-add ene_dram 1 0x71`. Needed before any memory lighting.
    RamAdd { controller: String, bus: u32, address: String },
    /// Find memory (RAM) lighting and set it up in one go: runs the hardware
    /// access setup if needed, scans the motherboard SMBus read-only at known
    /// addresses, adds the kits it finds and turns memory lighting on.
    RamSetup,
    /// List configured memory kits.
    RamList,
    /// Remove a configured memory kit by its number from ram-list.
    RamRemove { index: usize },
    /// Run without a window: D-Bus service, tray, effects and automation.
    Service,
}

fn store(cli: &Cli) -> ConfigStore {
    ConfigStore::new(cli.config.clone().unwrap_or_else(ConfigStore::default_dir))
}

fn local_manager(cli: &Cli) -> Manager {
    let mut m = Manager::new(store(cli), cli.mock);
    m.scan();
    m
}

fn print_devices(rows: &[(String, String, String, String)]) {
    if rows.is_empty() {
        println!("No devices found. Run `umbrella-rgb setup` if you have not yet, or `umbrella-rgb report`.");
    }
    for (id, name, kind, err) in rows {
        println!("{name}\t{kind}\t{id}{}", if err.is_empty() { String::new() } else { format!("\tERROR: {err}") });
    }
}

fn run_cli(cli: &Cli, cmd: &Cmd) -> anyhow::Result<()> {
    // Talk to a running instance when there is one, so we don't fight over devices.
    let remote = if cli.mock { None } else { dbus::Remote::connect() };
    match cmd {
        Cmd::List => match &remote {
            Some(r) => print_devices(&r.call::<_, Vec<(String, String, String, String)>>("List", &()).map_err(anyhow::Error::msg)?),
            None => {
                let m = local_manager(cli);
                let rows: Vec<_> = m
                    .devices
                    .iter()
                    .map(|d| {
                        (d.info().id.clone(), d.info().name.clone(), d.info().kind.label().to_string(), d.error.clone().unwrap_or_default())
                    })
                    .collect();
                print_devices(&rows);
                for n in &m.notes {
                    eprintln!("note: {}", n.text);
                }
            }
        },
        Cmd::Apply { profile } => {
            match &remote {
                Some(r) => r.call::<_, ()>("ApplyProfile", &(profile.as_str(),)).map_err(anyhow::Error::msg)?,
                None => {
                    let mut m = local_manager(cli);
                    let took = m.apply_profile(profile).map_err(anyhow::Error::msg)?;
                    println!("Applied '{profile}' in {} ms", took.as_millis());
                    if m.profiles.iter().any(|p| p.name.eq_ignore_ascii_case(profile) && p.effect.is_some()) {
                        eprintln!("This profile has a software effect, which needs Umbrella RGB running (start the app or `umbrella-rgb service`).");
                    }
                }
            }
        }
        Cmd::Color { device, hex } => match &remote {
            Some(r) => r.call::<_, ()>("Color", &(device.as_str(), hex.as_str())).map_err(anyhow::Error::msg)?,
            None => {
                let c: umbrella_core::Rgb = hex.parse()?;
                let mut m = local_manager(cli);
                let targets: Vec<usize> = if device.eq_ignore_ascii_case("all") {
                    (0..m.devices.len()).collect()
                } else {
                    vec![m.device_index(device).ok_or_else(|| anyhow::anyhow!("no device '{device}'. See `umbrella-rgb list`."))?]
                };
                for i in targets {
                    m.set_led_colors(i, &[], c);
                    if let Some(e) = &m.devices[i].error {
                        eprintln!("{}: {e}", m.devices[i].info().name);
                    }
                }
            }
        },
        Cmd::Off | Cmd::On => {
            let off = matches!(cmd, Cmd::Off);
            match &remote {
                Some(r) => r.call::<_, ()>(if off { "Off" } else { "On" }, &()).map_err(anyhow::Error::msg)?,
                None => local_manager(cli).set_all_off(off),
            }
        }
        Cmd::Preset { name } => match &remote {
            Some(r) => r.call::<_, ()>("ApplyPreset", &(name.as_str(),)).map_err(anyhow::Error::msg)?,
            None => {
                let mut m = local_manager(cli);
                let p = m
                    .all_presets()
                    .into_iter()
                    .find(|p| p.name.eq_ignore_ascii_case(name))
                    .ok_or_else(|| anyhow::anyhow!("no preset '{name}'"))?;
                m.apply_preset(&p, &[]);
            }
        },
        Cmd::Profiles => {
            for p in store(cli).list_profiles()? {
                println!("{}", p.name);
            }
        }
        Cmd::Presets => {
            let m = Manager::new(store(cli), true);
            for p in m.all_presets() {
                println!("{}{}", p.name, if p.builtin { " (built in)" } else { "" });
            }
        }
        Cmd::GpuInfo => {
            let t = umbrella_drivers::DeviceTables::load(Some(&store(cli).dir().join("devices")));
            print!("{}", umbrella_drivers::unknown::gpu_info("/sys".as_ref(), "/dev".as_ref(), &t));
        }
        Cmd::GpuDebug => {
            let t = umbrella_drivers::DeviceTables::load(Some(&store(cli).dir().join("devices")));
            print!("{}", umbrella_drivers::unknown::gpu_debug_dump("/sys".as_ref(), "/dev".as_ref(), &t));
            // Run the real GPU detection (no HID/USB/RAM) and show each probe's outcome.
            let mut o = umbrella_drivers::DetectOptions::system(t);
            o.usb_enabled = false;
            o.open_hid = Box::new(|_| Err(umbrella_drivers::DriverError::Unsupported));
            let r = umbrella_drivers::detect(&o);
            println!("\nDetection:");
            for g in &r.gpus {
                for p in &g.probes {
                    println!("  {} 0x{:02X} {}: {}", p.adapter, p.address, p.controller, p.outcome);
                }
            }
            for c in &r.controllers {
                println!("  found {} ({})", c.info().name, c.info().driver);
            }
            for n in r.notes.iter().map(|n| &n.text).chain(&r.permission_denied) {
                println!("  note: {n}");
            }
        }
        Cmd::Report => {
            let t = umbrella_drivers::DeviceTables::load(Some(&store(cli).dir().join("devices")));
            print!("{}", umbrella_drivers::unknown::report("/sys".as_ref(), "/dev".as_ref(), &t));
        }
        Cmd::UdevRules => print!("{}", permissions::udev_rules(&umbrella_drivers::DeviceTables::builtin())),
        Cmd::Setup { undo } => {
            let msg = permissions::run_setup(&umbrella_drivers::DeviceTables::builtin(), !undo).map_err(anyhow::Error::msg)?;
            println!("{msg}");
        }
        Cmd::RamAdd { controller, bus, address } => {
            let address = u8::from_str_radix(address.trim_start_matches("0x"), 16)?;
            let t = umbrella_drivers::DeviceTables::builtin();
            if !t.smbus.iter().any(|e| &e.controller == controller && e.addresses.contains(&address)) {
                anyhow::bail!(
                    "0x{address:02X} is not a known address for '{controller}'. Known kits: {}",
                    t.smbus.iter().map(|e| format!("{} ({})", e.controller, e.name)).collect::<Vec<_>>().join(", ")
                );
            }
            let st = store(cli);
            let mut s = st.load_settings()?;
            s.ram_kits.push(RamKit { controller: controller.clone(), bus: *bus, address });
            st.save_settings(&s)?;
            println!("Added. Turn on memory lighting in Settings, then rescan.");
        }
        Cmd::RamSetup => ram_setup(cli, remote.is_some())?,
        Cmd::RamList => {
            for (i, k) in store(cli).load_settings()?.ram_kits.iter().enumerate() {
                println!("{i}: {} on /dev/i2c-{} at 0x{:02X}", k.controller, k.bus, k.address);
            }
        }
        Cmd::RamRemove { index } => {
            let st = store(cli);
            let mut s = st.load_settings()?;
            if *index < s.ram_kits.len() {
                s.ram_kits.remove(*index);
                st.save_settings(&s)?;
            }
        }
        Cmd::Service => run_service(cli)?,
    }
    Ok(())
}

fn ram_setup(cli: &Cli, app_running: bool) -> anyhow::Result<()> {
    use std::io::{BufRead, IsTerminal, Write};
    use umbrella_drivers::i2c::{I2cBus, LinuxI2cBus};
    use umbrella_drivers::pci::{enumerate_i2c, I2cAdapter};
    if cli.mock {
        anyhow::bail!("ram-setup needs real hardware.");
    }
    if app_running {
        // The running app would overwrite the new settings when it saves its own.
        anyhow::bail!("Quit Umbrella RGB first (tray icon → Quit), then run this again.");
    }
    let other_program_open = std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| std::fs::read_to_string(e.path().join("comm")).is_ok_and(|c| c.trim().eq_ignore_ascii_case("openrgb")));
    if other_program_open {
        anyhow::bail!("Another RGB program (OpenRGB) is running. Close it first: two programs on one bus corrupt each other.");
    }
    let t = umbrella_drivers::DeviceTables::builtin();
    let open = |a: &I2cAdapter| LinuxI2cBus::open(&a.dev_path, &a.name).ok().map(|b| Arc::new(b) as Arc<dyn I2cBus>);
    let smbus = || enumerate_i2c("/sys".as_ref(), "/dev".as_ref()).into_iter().filter(|a| a.is_smbus_host()).collect::<Vec<_>>();
    // Adapters show in sysfs even before i2c-dev is loaded; only opening them needs the setup.
    let mut adapters = smbus();
    if adapters.is_empty() {
        for h in permissions::kernel_hints("/sys".as_ref(), &std::fs::read_to_string("/proc/cmdline").unwrap_or_default()) {
            eprintln!("{h}");
        }
        anyhow::bail!("No motherboard SMBus was found, so memory lighting can't be reached yet.");
    }
    if !adapters.iter().any(|a| open(a).is_some()) {
        println!("Setting up hardware access (you may be asked for your password)…");
        println!("{}", permissions::run_setup(&t, true).map_err(anyhow::Error::msg)?);
        adapters = smbus();
    }
    if !adapters.iter().any(|a| open(a).is_some()) {
        anyhow::bail!("No permission to open the SMBus yet. Log out and back in, then run `umbrella-rgb ram-setup` again.");
    }
    let hits = umbrella_drivers::unknown::scan_ram(&adapters, &t, &open);
    if hits.is_empty() {
        anyhow::bail!(
            "No memory lighting controller answered at a known address. If your kit is not under Supported devices, \
             run `umbrella-rgb report` and open an issue."
        );
    }
    let name = |c: &str, addr: u8| {
        t.smbus.iter().find(|e| e.controller == c && e.addresses.contains(&addr)).map(|e| e.name.clone()).unwrap_or_else(|| c.into())
    };
    let st = store(cli);
    let mut s = st.load_settings()?;
    // Modules of one kit share a range, so one answer covers them all.
    let mut chosen: HashMap<Vec<String>, String> = HashMap::new();
    for h in hits {
        let controller = match h.controllers.as_slice() {
            [one] => one.clone(),
            many => match chosen.get(many) {
                Some(c) => c.clone(),
                None => {
                    // These kits can't be told apart without writing to them, so ask.
                    if !std::io::stdin().is_terminal() {
                        anyhow::bail!(
                            "A memory kit answered at 0x{:02X}, which more than one kit uses. Run this in a terminal to choose, \
                             or add it with `umbrella-rgb ram-add <kit> {} 0x{:02X}`.",
                            h.address,
                            h.bus,
                            h.address
                        );
                    }
                    println!("A memory kit answered at 0x{:02X}. Which one do you have?", h.address);
                    for (i, c) in many.iter().enumerate() {
                        println!("  {}) {}", i + 1, name(c, h.address));
                    }
                    print!("Number: ");
                    std::io::stdout().flush()?;
                    let mut line = String::new();
                    std::io::stdin().lock().read_line(&mut line)?;
                    let i: usize = line.trim().parse().unwrap_or(0);
                    let Some(c) = i.checked_sub(1).and_then(|i| many.get(i)) else { anyhow::bail!("No kit chosen; nothing changed.") };
                    chosen.insert(many.to_vec(), c.clone());
                    c.clone()
                }
            },
        };
        if s.ram_kits.iter().any(|k| k.bus == h.bus && k.address == h.address) {
            println!("Already set up: {} on /dev/i2c-{} at 0x{:02X}", name(&controller, h.address), h.bus, h.address);
            continue;
        }
        println!("Found {} on /dev/i2c-{} at 0x{:02X}", name(&controller, h.address), h.bus, h.address);
        s.ram_kits.push(RamKit { controller, bus: h.bus, address: h.address });
    }
    s.smbus_ram_enabled = true;
    st.save_settings(&s)?;
    println!("Memory lighting is on. Start Umbrella RGB to control it.");
    Ok(())
}

/// Shared startup for the GUI and the headless service.
pub(crate) fn start_backend(cli: &Cli) -> Arc<Mutex<Manager>> {
    let mut m = Manager::new(store(cli), cli.mock);
    m.scan();
    // Read before the profile restore, which resets them.
    let (last_effect, last_reactive) = (m.settings.last_effect.clone(), m.settings.last_reactive.clone());
    if m.settings.restore_on_start {
        if let Some(p) = m.settings.last_profile.clone() {
            if let Err(e) = m.apply_profile(&p) {
                log::info!("could not restore profile: {e}");
            }
        }
        // Then what was on screen when the app last ran, which may differ from the profile.
        m.restore_last_session();
    }
    // Resume what was running last. Screen modes are left off: they would ask
    // for screen access every time the app starts.
    use crate::reactive::{AudioStyle, Reactive};
    let color = m.settings.recent_colors.first().copied().unwrap_or(umbrella_core::Rgb::WHITE);
    match (last_effect, last_reactive.as_str()) {
        (Some(fx), _) => m.set_effect(Some(fx)),
        (None, "Music spectrum") => m.set_reactive(Some(Reactive::audio(AudioStyle::Spectrum, color, m.settings.audio_gain))),
        (None, "Music beat") => m.set_reactive(Some(Reactive::audio(AudioStyle::BeatPulse, color, m.settings.audio_gain))),
        (None, "Temperature") => m.set_reactive(Some(Reactive::temperature(m.settings.temperature.clone()))),
        _ => {}
    }
    let gen0 = m.generation;
    let m = Arc::new(Mutex::new(m));
    // shortcut: fixed 10 s delay; the GPU went back to white after a write at login
    // (2026-12-16). Upgrade to a readiness check if a device needs one.
    let m2 = m.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(10));
        let mut g = m2.lock();
        // Skip if the user already changed something: that was written just now.
        if g.generation == gen0 {
            g.reapply();
        }
    });
    spawn_effects(m.clone());
    system::spawn_automation(m.clone());
    if !cli.mock {
        system::spawn_resume_watcher(m.clone());
        spawn_hotplug(m.clone());
    }
    m
}

/// The effects loop: renders frames at the configured rate.
fn spawn_effects(m: Arc<Mutex<Manager>>) {
    std::thread::Builder::new()
        .name("effects".into())
        .spawn(move || loop {
            let fps = umbrella_core::effects::clamp_fps(m.lock().settings.fps);
            let start = std::time::Instant::now();
            m.lock().tick();
            let frame = Duration::from_secs_f64(1.0 / fps as f64);
            // Always pause a little: with slow hardware a frame can take longer than
            // its slot, and the window must still get the lock to refresh.
            std::thread::sleep(frame.checked_sub(start.elapsed()).unwrap_or_default().max(Duration::from_millis(4)));
        })
        .expect("spawn effects thread");
}

/// Rescan when USB devices come and go.
fn spawn_hotplug(m: Arc<Mutex<Manager>>) {
    let (tx, rx) = std::sync::mpsc::channel();
    if !umbrella_drivers::hotplug::spawn(tx) {
        log::info!("hot-plug events unavailable; use Rescan");
        return;
    }
    std::thread::Builder::new()
        .name("hotplug-rescan".into())
        .spawn(move || {
            while let Ok(ev) = rx.recv() {
                // Let udev apply permissions, and coalesce bursts of events.
                std::thread::sleep(Duration::from_millis(800));
                while rx.try_recv().is_ok() {}
                log::info!("device {} ({}) → rescanning", ev.action, ev.subsystem);
                let mut g = m.lock();
                g.scan();
                if let Some(p) = g.active_profile.clone() {
                    let _ = g.apply_profile(&p);
                }
            }
        })
        .expect("spawn hotplug thread");
}

fn run_service(cli: &Cli) -> anyhow::Result<()> {
    if dbus::Remote::connect().is_some() {
        anyhow::bail!("Umbrella RGB is already running.");
    }
    let m = start_backend(cli);
    let _conn = dbus::serve(m.clone(), Arc::new(|| {}))?;
    let quit = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let q2 = quit.clone();
    let _tray = tray::spawn(
        m.clone(),
        Arc::new(move |a| {
            if let tray::TrayAction::Quit = a {
                q2.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        }),
    );
    println!("Umbrella RGB service running (D-Bus name {}).", dbus::NAME);
    while !quit.load(std::sync::atomic::Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(300));
    }
    // Save the look, then drop the controllers so deferred writes are sent (see ui::run).
    let mut g = m.lock();
    g.save_last_session();
    g.devices.clear();
    drop(g);
    Ok(())
}

fn main() {
    let cli = Cli::parse();
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(if cli.verbose { "debug" } else { "info" })).init();
    if let Some(cmd) = &cli.cmd {
        if let Err(e) = run_cli(&cli, cmd) {
            eprintln!("umbrella-rgb: {e}");
            std::process::exit(1);
        }
        return;
    }
    // A second launch just brings the running window forward.
    if !cli.mock {
        if let Some(r) = dbus::Remote::connect() {
            let _ = r.call::<_, ()>("Show", &());
            return;
        }
    }
    if let Err(e) = ui::run(&cli) {
        eprintln!("umbrella-rgb: {e}");
        std::process::exit(1);
    }
}
