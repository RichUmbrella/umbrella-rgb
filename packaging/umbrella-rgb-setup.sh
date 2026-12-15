#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-or-later
#
# Umbrella RGB first-run setup. Run by the app through pkexec (never run the
# app itself as root). It only ever touches these two files:
#   /etc/udev/rules.d/60-umbrella-rgb.rules
#   /etc/modules-load.d/umbrella-rgb.conf
#
#   umbrella-rgb-setup.sh install RULES_FILE   install rules, load i2c-dev now and at boot
#   umbrella-rgb-setup.sh uninstall            remove exactly those two files
set -eu
PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
export PATH

RULES=/etc/udev/rules.d/60-umbrella-rgb.rules
MODS=/etc/modules-load.d/umbrella-rgb.conf

reload() {
    udevadm control --reload-rules || true
    udevadm trigger --action=change --subsystem-match=hidraw --subsystem-match=usb --subsystem-match=i2c-dev || true
}

case "${1:-}" in
install)
    src="${2:?rules file missing}"
    [ -f "$src" ] || { echo "rules file not found: $src" >&2; exit 2; }
    # Accept only comments, blank lines and rules that give the logged-in
    # user (uaccess) access to i2c-dev, hidraw or usb nodes of given IDs.
    bad=$(grep -vE \
        -e '^(#.*)?$' \
        -e '^KERNEL=="i2c-\[0-9\]\*", SUBSYSTEM=="i2c-dev", TAG\+="uaccess"$' \
        -e '^SUBSYSTEM=="hidraw", ATTRS\{idVendor\}=="[0-9a-f]{4}", ATTRS\{idProduct\}=="[0-9a-f]{4}", TAG\+="uaccess"$' \
        -e '^SUBSYSTEM=="usb", ATTR\{idVendor\}=="[0-9a-f]{4}", ATTR\{idProduct\}=="[0-9a-f]{4}", TAG\+="uaccess"$' \
        "$src" || true)
    if [ -n "$bad" ]; then
        echo "refusing to install: unexpected line(s):" >&2
        echo "$bad" >&2
        exit 3
    fi
    install -m 0644 -o root -g root "$src" "$RULES"
    printf '# Umbrella RGB: I2C access for RGB controllers on graphics cards and memory\ni2c-dev\n' > "$MODS"
    chmod 0644 "$MODS"
    modprobe i2c-dev || true
    reload
    echo "Umbrella RGB setup installed."
    ;;
uninstall)
    rm -f "$RULES" "$MODS"
    reload
    echo "Umbrella RGB setup removed."
    ;;
*)
    echo "usage: $0 install RULES_FILE | uninstall" >&2
    exit 64
    ;;
esac
