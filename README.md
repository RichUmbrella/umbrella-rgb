# ☂ Umbrella RGB

https://github.com/user-attachments/assets/77ca0561-04dc-40d3-86b0-8cd84c8fe2e3

Open source RGB lighting control for Linux, written in Rust with a [Slint](https://slint.dev) interface, shipped as a single AppImage.

- Native drivers for graphics cards, motherboards, memory, fans and peripherals.
- Anything else [OpenRGB](https://openrgb.org) supports shows up too, through its SDK server.
- Colour wheel with eyedropper, a picture of each device with clickable LEDs, presets, profiles, software effects synced across devices, music / screen / temperature reactive modes, tray icon, start on login, automatic profile switching, CLI and D-Bus.

Licence: **GPL-2.0-or-later** (see [LICENSE](LICENSE)).

![Umbrella RGB home screen with an effect running](docs/screenshots/home-effect.png)

<table>
  <tr>
    <td><img src="docs/screenshots/devices.png" alt="Devices page: a picture of the graphics card with a colour wheel, hex and RGB inputs"></td>
    <td><img src="docs/screenshots/effects.png" alt="Effects page: twelve software effects with a live settings panel"></td>
  </tr>
  <tr>
    <td align="center"><b>Devices</b>: pick LEDs on a picture of each device</td>
    <td align="center"><b>Effects</b>: synced across every device</td>
  </tr>
  <tr>
    <td><img src="docs/screenshots/presets.png" alt="Presets page with built-in looks"></td>
    <td><img src="docs/screenshots/reactive.png" alt="Reactive page: music, screen and temperature modes"></td>
  </tr>
  <tr>
    <td align="center"><b>Presets</b>: one-click looks</td>
    <td align="center"><b>Reactive</b>: music, screen and temperature</td>
  </tr>
  <tr>
    <td><img src="docs/screenshots/home.png" alt="Home page with the colour picker and hex input"></td>
    <td><img src="docs/screenshots/profiles.png" alt="Profiles and automation page"></td>
  </tr>
  <tr>
    <td align="center"><b>Home</b>: one colour for everything</td>
    <td align="center"><b>Profiles</b>: switch by program or time of day</td>
  </tr>
</table>

Screenshots use the built-in virtual devices (`--mock`).

## Install

1. Download `Umbrella_RGB-<version>-x86_64.AppImage` from the [Releases page](https://github.com/RichUmbrella/umbrella-rgb/releases/latest).
2. Make it executable and run it:

   ```sh
   chmod +x Umbrella_RGB-*-x86_64.AppImage
   ./Umbrella_RGB-*-x86_64.AppImage
   ```

It runs on current Fedora, Ubuntu 22.04 LTS and newer, and Arch with no extra packages. If your system has no FUSE (rare on desktops), run it with `--appimage-extract-and-run`.

## First-run setup

On first start Umbrella RGB checks whether it can reach your hardware. If not, it explains what is needed and offers **Set up access**. That one button runs a small bundled script through `pkexec` (you type your password once) which:

- installs `/etc/udev/rules.d/60-umbrella-rgb.rules`, giving **the logged-in user** (via systemd's `uaccess` tag, not world-writable permissions) access to the supported USB lighting controllers and to `/dev/i2c-*`;
- loads the `i2c-dev` kernel module now and at every boot (`/etc/modules-load.d/umbrella-rgb.conf`);
- reloads udev.

**Undo setup** (Settings → Hardware access, or `umbrella-rgb setup --undo`) removes exactly those two files. The app itself never runs as root.

The script checks every rule line against a strict pattern before installing it. You can read the rules first with `umbrella-rgb udev-rules`, or do the setup by hand:

```sh
umbrella-rgb udev-rules | sudo tee /etc/udev/rules.d/60-umbrella-rgb.rules
echo i2c-dev | sudo tee /etc/modules-load.d/umbrella-rgb.conf
sudo modprobe i2c-dev && sudo udevadm control --reload-rules && sudo udevadm trigger
```

### Kernel parameters

Umbrella RGB never edits your boot loader. If something needs a kernel parameter it tells you the exact command, for example on AMD boards whose SMBus is hidden by ACPI (needed only for memory lighting):

- Fedora: `sudo grubby --update-kernel=ALL --args="acpi_enforce_resources=lax"`
- Ubuntu: add `acpi_enforce_resources=lax` to `GRUB_CMDLINE_LINUX_DEFAULT` in `/etc/default/grub`, then `sudo update-grub`
- Arch: add it to your boot loader entry

**AMD graphics cards** need Linux **6.15 or newer**: older amdgpu versions do not expose the OEM I2C bus that carries the RGB controller.

## Supported devices

| Family | Connection | Notes |
|---|---|---|
| **Gigabyte RGB Fusion 2 GPU** (8-byte protocol) | I2C (amdgpu / NVIDIA) | Static, breathing, flashing, double flash, colour cycle, gradient, wave, colour shift, tricolour, off; brightness, speed, save to card |
| **Gigabyte RGB Fusion 2 GPU, "Blackwell" protocol** (RTX 50, RX 9060/9070) | I2C | Static, direct, breathing, flashing, double flash, colour cycle, wave, gradient, colour shift, dazzle; per-zone colours; save to card |
| ASUS Aura | USB HID | Motherboards and addressable header controllers |
| Gigabyte RGB Fusion 2 motherboard | USB HID (ITE IT8297/5702/5711) | Hardware effects on the 8 effect slots |
| MSI Mystic Light | USB HID | 162- and 185-byte boards (122 models) |
| Memory: ENE / ASUS Aura DRAM (incl. G.Skill Trident Z RGB), Corsair Vengeance RGB, Kingston Fury | SMBus | Opt-in only, see below |
| Corsair Lighting Node Core/Pro, Commander Pro, LS100 | USB HID | Direct per-LED |
| Razer Chroma | USB HID | 172 keyboards, mice, mats, headsets (extended/linear/standard matrix) |
| Logitech HID++ 2.0 (RGB effects 0x8070/0x8071) | USB HID | G502 HERO, G Pro Wireless (wired) |
| SteelSeries Rival 3 | USB HID | |
| NZXT Hue 2, Smart Device V2, RGB & Fan Controller, Kraken X3 | USB HID | Legacy protocol |
| Lian Li Uni Hub | USB | |
| **Everything OpenRGB supports** | OpenRGB SDK (127.0.0.1:6742) | Start OpenRGB with its SDK server; duplicates of native devices are hidden |

The full lists live in [`drivers/devices/*.toml`](drivers/devices).

### Graphics card safety

Writing to the wrong I2C address on a graphics card or memory bus can damage firmware, so Umbrella RGB is strict:

1. Cards are found through sysfs: GPU vendor plus Gigabyte subsystem vendor `0x1458`, with device and subsystem IDs read from `/sys/bus/pci/devices/*/`.
2. Only I2C buses that belong to that card are used, and on AMD only amdgpu's *OEM* bus.
3. At the table address, a **read-only** transaction checks that something answers.
4. Only when the PCI IDs exactly match a device-table entry **and** the address answered, OpenRGB's identify query is sent and checked.
5. A Gigabyte card that is not in the table gets **no writes at all**. Use **Tools → GPU debug (read-only)** or `umbrella-rgb gpu-info` and open an issue.

### Memory (RAM)

Memory lighting is off until you set it up. Quit Umbrella RGB, then run one command:

```sh
./Umbrella_RGB-*-x86_64.AppImage ram-setup     # or: umbrella-rgb ram-setup
```

It runs the hardware access setup if that hasn't been done, checks the motherboard SMBus with read-only probes at the known memory addresses, adds every kit it finds and turns memory lighting on. Nothing is written to your memory while it looks. Corsair Vengeance RGB and Kingston Fury DDR4 use the same addresses, so if a kit answers there it asks which one you have. Then start Umbrella RGB.

If no SMBus is found on an AMD board, see [Kernel parameters](#kernel-parameters). To add a kit by hand instead: `umbrella-rgb ram-add ene_dram 1 0x71` (controller, `/dev/i2c-N` bus number, address); `umbrella-rgb ram-list` shows what is set up.

## Using it

- **Lighting**: pick a device, click LEDs (Shift/Ctrl to add, drag a box to select many, arrow keys and Space work too), choose a colour on the wheel. Tick several devices and press *Copy look to N ticked* to give them one look.
- **Presets**: 35 built-in looks in five groups (vivid, calm, nature, seasonal, solid), plus your own (rename, copy, delete with undo). One click applies a look.
- **Effects**: Rainbow, spectrum cycle, breathing, wave, ripple, gradient, starfield, comet, fire, aurora, scanner, rain. Speed, direction, colours and ready-made palettes change live while an effect runs. With *Flow across all devices* one effect flows across GPU, RAM and fans in their physical order. Frame rate is adjustable (default 30 fps).
- **Reactive**: music (PipeWire, spectrum or beat pulse), screen (XDG ScreenCast portal; needs GStreamer's PipeWire plugin), temperature (hwmon sensors with a cold→hot gradient).
- **Profiles & automation**: save everything as a profile; switch from the top bar, the tray, the CLI, when a program runs, or at a time of day. Your last look is restored at login and after resume.
- **All lights off** and **global brightness** are always in the top bar.

### Command line

```sh
umbrella-rgb list
umbrella-rgb apply Gaming
umbrella-rgb color "Graphics card name or id" '#ff8800'   # or: color all '#ff8800'
umbrella-rgb off            # and: on
umbrella-rgb preset "Rainbow Wave"
umbrella-rgb gpu-info       # IDs of your graphics cards, no hardware access
umbrella-rgb report         # device report for a GitHub issue
umbrella-rgb service        # run headless (tray + D-Bus + effects)
umbrella-rgb --mock         # the full UI with virtual devices
```

When the app is running, CLI commands go to it over D-Bus.

### D-Bus

Name `org.umbrellargb.UmbrellaRGB`, object `/org/umbrellargb/UmbrellaRGB`, interface `org.umbrellargb.UmbrellaRGB`: `List`, `ListProfiles`, `ListPresets`, `ApplyProfile(s)`, `ApplyPreset(s)`, `Color(s device, s hex)`, `Off`, `On`, `SetBrightness(y)`, `Show`, property `ActiveProfile`.

```sh
busctl --user call org.umbrellargb.UmbrellaRGB /org/umbrellargb/UmbrellaRGB org.umbrellargb.UmbrellaRGB ApplyProfile s Gaming
```

## Configuration

TOML files in `~/.config/umbrella-rgb/` (`settings.toml`, `presets.toml`, `profiles/*.toml`, and `last-session.toml`, the look restored at the next start). Every write goes to a temporary file that is then renamed, so a crash never leaves a half-written file. Settings → *Export* / *Import* use `~/umbrella-rgb-settings.toml`.

## Adding a device

Device IDs live in data files, so most additions are one entry in a pull request:

- **A Gigabyte graphics card**: run `umbrella-rgb gpu-info`. It prints a ready `[[gpu]]` entry with your card's IDs. Use **Tools → GPU debug** to see which address answers (0x73 / 0x75 / 0x71 / 0x62 …), add the entry to [`drivers/devices/gpu.toml`](drivers/devices/gpu.toml), and set `verified = true` once you've seen the lights change.
- **A USB device on a supported protocol**: add `[[usb]]` with `controller`, `name`, `vid`, `pid` (and `interface` / `usage_page` if needed) to [`drivers/devices/usb.toml`](drivers/devices/usb.toml).
- You can test without rebuilding by putting the same TOML in `~/.config/umbrella-rgb/devices/mine.toml`.
- **Unknown hardware**: **Tools → Unknown device helper** lists HID devices no driver claims and known I2C addresses that answer (read-only), and **Save report** writes `~/umbrella-rgb-report.txt` to attach to an issue.

New protocols go in `drivers/src/controllers/` behind the `RgbController` trait; see [CONTRIBUTING.md](CONTRIBUTING.md).

## Building

```sh
cargo build --release          # binary in target/release/umbrella-rgb
cargo test --all
scripts/build-appimage.sh      # dist/Umbrella_RGB-<version>-x86_64.AppImage
```

Build dependencies on Debian/Ubuntu: `libfontconfig1-dev libxkbcommon-dev`.

## Credits

Umbrella RGB stands on the work of **[OpenRGB](https://gitlab.com/CalcProgrammer1/OpenRGB)** (Adam Honse and contributors, GPL-2.0-or-later). The Gigabyte RGB Fusion 2 GPU and Blackwell, ASUS Aura USB, Gigabyte Fusion 2 USB, MSI Mystic Light, ENE SMBus, Corsair Vengeance, Kingston Fury, Corsair Lighting Node, Razer, Logitech HID++, SteelSeries Rival 3, NZXT Hue 2 and Lian Li Uni Hub protocols, the GPU / Razer / MSI device tables and the SDK network protocol are ported from OpenRGB; each ported file says so. Packet tests compare against bytes produced by compiling OpenRGB's own controller code (`tools/openrgb-reference/`). Razer support in OpenRGB credits [OpenRazer](https://openrazer.github.io). Thank you.
