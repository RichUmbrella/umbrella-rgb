# Contributing to Umbrella RGB

Thanks for helping! Small, focused pull requests are easiest to review.

## Layout

| Crate | What it holds |
|---|---|
| `core/` | Device model (device → zones → LEDs, modes), colours, effects engine, presets, profiles, config. No UI or hardware code. |
| `drivers/` | `RgbController` trait, I2C/SMBus, hidraw and usbfs layers, one module per controller family in `src/controllers/`, device tables in `devices/*.toml`, detection, mock backend, unknown-device helper. |
| `openrgb-client/` | OpenRGB SDK protocol client. |
| `app/` | Slint UI (`ui/*.slint`), device manager, CLI, D-Bus, tray, permissions, reactive modes. |

## Rules for drivers

- **Never write to an I2C/SMBus address that is not positively identified.** Probing is read-only. Only `I2cProbe::identified()` gives you a write-capable `I2cDevice`, and only detection code (which checks the device tables) can create the `Identification` it needs. Keep it that way. One exception, approved by the maintainer: Gigabyte "Blackwell-style" GPU controllers (RX 9070 series) answer nothing until queried, so detection sends OpenRGB's exact 64-byte identify query (`10 01 00…`) to 0x75, and only on an AMDGPU OEM bus of a card whose PCI subsystem ID is in `gpu.toml`. Colour writes still need the identify reply to match.
- Hardware errors are not fatal: return a `DriverError`, the manager shows it next to the device and carries on.
- Set `min_write_interval_ms` in `DeviceInfo` to what the controller can take.
- Put IDs and addresses in `drivers/devices/*.toml`, not in code.
- If you port from OpenRGB, say so in the file header (`Ported from OpenRGB <path>, GPL-2.0-or-later`) and keep the SPDX header.

## Packet tests against OpenRGB

`tools/openrgb-reference/` contains small C++ programs that compile OpenRGB's real controller sources against recording stubs (`stubs/`) and print every packet. Their output is stored in `drivers/tests/reference/*.txt`, and each driver's `matches_openrgb_reference` test replays the same calls and compares byte for byte.

To regenerate or add one:

```sh
git clone --depth 1 https://gitlab.com/CalcProgrammer1/OpenRGB.git /tmp/OpenRGB
cd tools/openrgb-reference
R=/tmp/OpenRGB/Controllers
g++ -std=c++17 -Istubs -I$R/GigabyteRGBFusion2GPUController gpu.cpp \
    $R/GigabyteRGBFusion2GPUController/GigabyteRGBFusion2GPUController.cpp -o gpu && ./gpu
```

## Before you push

```sh
cargo fmt --all
cargo clippy --all-targets -- -D warnings
cargo test --all
cargo run -p umbrella-rgb -- udev-rules > packaging/60-umbrella-rgb.rules   # if you changed usb.toml
```

You can try the whole UI without hardware: `cargo run -p umbrella-rgb -- --mock`.

## Reporting a device

Run **Tools → Unknown device helper** (or `umbrella-rgb report`) and attach the saved report. For graphics cards, also attach `umbrella-rgb gpu-info` and the **GPU debug (read-only)** output.

## Licence

By contributing you agree that your contribution is licensed under GPL-2.0-or-later.
