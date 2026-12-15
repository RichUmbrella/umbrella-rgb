#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-2.0-or-later
#
# Hardware test for Umbrella RGB. Writes a log next to this repo.
#
#   scripts/hw-test.sh               read-only checks (detection, GPU register dump)
#   scripts/hw-test.sh --write-test  also cycles each detected device red/green/blue
#                                    (asks before every device)
#
# Never run this as root. OpenRGB must be closed for the hardware steps: two
# programs talking to the same I2C bus or USB device at once can interleave
# transactions, and on a GPU bus that is how firmware gets corrupted.
set -u

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
APP="$ROOT/dist/Umbrella_RGB-0.1.0-x86_64.AppImage"
LOG="$ROOT/hw-test-$(date +%Y%m%d-%H%M%S).log"
WRITE_TEST=0
[ "${1:-}" = "--write-test" ] && WRITE_TEST=1

if [ "$(id -u)" = "0" ]; then
    echo "Don't run this as root. Run it as your normal user." >&2
    exit 1
fi
if [ ! -x "$APP" ]; then
    echo "AppImage not found at $APP" >&2
    exit 1
fi

exec > >(tee "$LOG") 2>&1
step() { printf '\n===== %s =====\n' "$*"; }

step "System"
date
uname -r
grep -E '^(NAME|VERSION)=' /etc/os-release
id
"$APP" --version

step "Graphics cards (lspci)"
lspci -nn | grep -Ei 'vga|display|3d' || true
for d in /sys/bus/pci/devices/*; do
    [ "$(cat "$d/class" 2>/dev/null | cut -c1-6)" = "0x0300" ] || continue
    echo "$(basename "$d") vendor=$(cat "$d/vendor") device=$(cat "$d/device") subsys=$(cat "$d/subsystem_vendor"):$(cat "$d/subsystem_device")"
done

step "I2C access"
lsmod | grep -E '^i2c_dev' || echo "i2c_dev module NOT loaded"
ls -l /dev/i2c-* 2>/dev/null || echo "no /dev/i2c-* nodes"
for a in /sys/class/i2c-adapter/i2c-*; do echo "$(basename "$a"): $(cat "$a/name" 2>/dev/null)"; done 2>/dev/null
ls -l /etc/udev/rules.d/60-umbrella-rgb.rules /etc/modules-load.d/umbrella-rgb.conf 2>/dev/null || echo "Umbrella RGB setup NOT installed"

step "OpenRGB"
if pgrep -a -i openrgb; then
    OPENRGB=1
    echo "OpenRGB is running (listed above)."
else
    OPENRGB=0
    echo "OpenRGB is not running."
fi
systemctl is-active openrgb 2>/dev/null && echo "(openrgb systemd service is active)"
# The SDK port is safe to query: Umbrella RGB can show OpenRGB's devices through it.
(exec 3<>/dev/tcp/127.0.0.1/6742) 2>/dev/null && echo "OpenRGB SDK server answers on 6742" || echo "no OpenRGB SDK server on 6742"

step "gpu-info (no hardware access)"
"$APP" gpu-info

if [ "$OPENRGB" = "1" ]; then
    step "STOPPED"
    echo "OpenRGB is running, so the hardware steps were skipped."
    echo "Close OpenRGB (and run 'sudo systemctl stop openrgb' if it's a service), then run this again."
    echo "Log: $LOG"
    exit 0
fi

step "list (detection: read probes, then identify/query packets to positively identified devices only)"
"$APP" -v list

step "gpu-debug (read-only register dump)"
"$APP" gpu-debug

step "report"
"$APP" report

if [ "$WRITE_TEST" = "1" ]; then
    step "Write test"
    mapfile -t IDS < <("$APP" list 2>/dev/null | awk -F'\t' 'NF>=3 {print $3}')
    for id in "${IDS[@]}"; do
        read -r -p "Cycle '$id' red, green, blue? Watch the device. [y/N] " ans </dev/tty
        [ "$ans" = "y" ] || { echo "skipped $id"; continue; }
        for c in '#ff0000' '#00ff00' '#0000ff'; do
            echo "$id -> $c"
            "$APP" color "$id" "$c"
            sleep 3
        done
        read -r -p "Did '$id' show red, then green, then blue? [y/n/partly] " seen </dev/tty
        echo "RESULT $id: $seen"
    done
fi

step "Done"
echo "Log: $LOG"
