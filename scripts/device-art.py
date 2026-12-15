#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
# Device illustrations for Umbrella RGB. Each device is a stack of layers:
# "body" layers are drawn as-is, "led" layers are pure white shapes the app tints
# with the device's live colours (Slint Image colorize accepts a gradient brush).
import math, pathlib, sys

OUT = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else ".")

DEFS = """
<linearGradient id="shroud" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#2b3038"/><stop offset="1" stop-color="#16191d"/></linearGradient>
<linearGradient id="metal" x1="0" y1="0" x2="1" y2="0"><stop offset="0" stop-color="#9aa1ab"/><stop offset="0.5" stop-color="#c9ced5"/><stop offset="1" stop-color="#6c727b"/></linearGradient>
<linearGradient id="gold" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#b9a679"/><stop offset="1" stop-color="#7f6e46"/></linearGradient>
<linearGradient id="spreader" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#3c424b"/><stop offset="0.55" stop-color="#22262c"/><stop offset="1" stop-color="#1a1d22"/></linearGradient>
<linearGradient id="frame" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#2c3139"/><stop offset="1" stop-color="#15181c"/></linearGradient>
<linearGradient id="cap" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#30353d"/><stop offset="1" stop-color="#1d2026"/></linearGradient>
<radialGradient id="well"><stop offset="0.6" stop-color="#090b0e"/><stop offset="1" stop-color="#14171b"/></radialGradient>
"""

CANOPY = "M-9 0 A9 9 0 0 1 9 0 Q4.5 -3 0 0 Q-4.5 -3 -9 0 Z"

def canopy(x, y, scale=1.0):
    return f'<path transform="translate({x} {y}) scale({scale})" d="{CANOPY}" fill="#fff"/>'

def blades(cx, cy, n, scale, fill="#2d323a", edge="#454b55"):
    out = []
    for i in range(n):
        a = 360 / n * i
        out.append(
            f'<path transform="translate({cx} {cy}) rotate({a:.1f}) scale({scale})" '
            f'd="M1.5,-7 C9,-10 16,-17 13.5,-24.5 C8,-24 1.5,-18 -2.5,-8.5 Z" '
            f'fill="{fill}" stroke="{edge}" stroke-width="{0.5/scale:.2f}"/>')
    return "".join(out)

# ---------------------------------------------------------------- graphics card
def gpu():
    W, H = 240, 110
    fans = [(62, 52), (126, 52), (190, 52)]
    body = [
        # PCIe bracket with vent slots
        '<rect x="3" y="8" width="11" height="90" rx="1.5" fill="url(#metal)"/>',
        *[f'<rect x="6.5" y="{16+i*9}" width="4" height="6" rx="1" fill="#4b5058"/>' for i in range(8)],
        # gold fingers
        '<rect x="58" y="88" width="104" height="10" rx="1" fill="url(#gold)"/>',
        *[f'<rect x="{60+i*4}" y="90" width="1" height="8" fill="#5e5236"/>' for i in range(25)],
        '<rect x="104" y="88" width="5" height="10" fill="#1e2125"/>',
        # PCB edge and backplate peeking under the shroud
        '<rect x="16" y="84" width="220" height="6" rx="1" fill="#0f1a14"/>',
        # shroud with chamfered corners
        '<path d="M24 12 H228 L236 20 V80 L228 88 H24 L16 80 V20 Z" fill="url(#shroud)" stroke="#3b414b" stroke-width="1"/>',
        # angular facets
        '<path d="M24 12 H70 L60 22 H18 V20 Z" fill="#33383f"/>',
        '<path d="M228 88 H180 L188 80 H236 V80 Z" fill="#101215"/>',
        '<path d="M16 46 L22 40 V64 L16 58 Z" fill="#101215"/>',
    ]
    for cx, cy in fans:
        body += [
            f'<circle cx="{cx}" cy="{cy}" r="29.5" fill="#0d0f12" stroke="#3b414b" stroke-width="1"/>',
            f'<circle cx="{cx}" cy="{cy}" r="26" fill="url(#well)"/>',
            blades(cx, cy, 11, 1.0),
            f'<circle cx="{cx}" cy="{cy}" r="8" fill="#1c1f24" stroke="#4b515b" stroke-width="0.8"/>',
            f'<circle cx="{cx}" cy="{cy}" r="3.2" fill="#2e333b"/>',
        ]
    led = [
        '<rect x="80" y="14.5" width="140" height="3" rx="1.5" fill="#fff"/>',
        '<rect x="78" y="13" width="144" height="6" rx="3" fill="#fff" opacity="0.18"/>',
    ]
    for cx, cy in fans:
        led += [
            f'<circle cx="{cx}" cy="{cy}" r="28" fill="none" stroke="#fff" stroke-width="2.2"/>',
            f'<circle cx="{cx}" cy="{cy}" r="27.5" fill="none" stroke="#fff" stroke-width="5" opacity="0.16"/>',
        ]
    return W, H, [("body", body), ("led", led)]

# ---------------------------------------------------------------- memory stick
def ram():
    W, H = 240, 110
    body = [
        # PCB and contacts (notch off-centre, like DDR5)
        '<rect x="16" y="66" width="208" height="20" fill="#16332a"/>',
        '<rect x="20" y="86" width="200" height="10" rx="1" fill="url(#gold)"/>',
        *[f'<rect x="{21+i*3.3:.1f}" y="88" width="0.9" height="8" fill="#5e5236"/>' for i in range(60)],
        '<rect x="117" y="84" width="6" height="14" fill="#202328"/>',
        # LED housing
        '<rect x="14" y="10" width="212" height="22" rx="5" fill="#0b0d10" stroke="#3b414b" stroke-width="1"/>',
        # heat spreader with facets
        '<path d="M12 30 H228 V72 L220 80 H20 L12 72 Z" fill="url(#spreader)" stroke="#4b515b" stroke-width="1"/>',
        '<path d="M12 30 H96 L76 50 H12 Z" fill="#4d535d" opacity="0.55"/>',
        '<path d="M228 80 H150 L166 64 H228 Z" fill="#0e1013" opacity="0.6"/>',
        '<rect x="96" y="46" width="48" height="14" rx="3" fill="#15181c"/>',
        '<path d="M14 31 H226" stroke="#6a717b" stroke-width="0.8"/>',
    ]
    led = [
        '<rect x="18" y="14" width="204" height="14" rx="3.5" fill="#fff" opacity="0.35"/>',
        '<rect x="20" y="17.5" width="200" height="7" rx="3" fill="#fff"/>',
    ]
    return W, H, [("body", body), ("led", led)]

# ---------------------------------------------------------------- case fan
def fan():
    W, H = 120, 120
    c = 60
    body = [
        '<rect x="4" y="4" width="112" height="112" rx="16" fill="url(#frame)" stroke="#3b414b" stroke-width="1"/>',
        *[f'<circle cx="{x}" cy="{y}" r="5" fill="#0b0d10" stroke="#4b515b" stroke-width="0.8"/>'
          for x in (17, 103) for y in (17, 103)],
        f'<circle cx="{c}" cy="{c}" r="52" fill="#0d0f12"/>',
        f'<circle cx="{c}" cy="{c}" r="46" fill="url(#well)"/>',
        blades(c, c, 9, 1.75, fill="#2a2f37", edge="#4b515b"),
        f'<circle cx="{c}" cy="{c}" r="14" fill="#1c1f24" stroke="#4b515b" stroke-width="1"/>',
        f'<circle cx="{c}" cy="{c}" r="9" fill="#262a31"/>',
    ]
    led = [
        f'<circle cx="{c}" cy="{c}" r="49" fill="none" stroke="#fff" stroke-width="3.5"/>',
        f'<circle cx="{c}" cy="{c}" r="48" fill="none" stroke="#fff" stroke-width="9" opacity="0.15"/>',
        f'<circle cx="{c}" cy="{c}" r="5" fill="#fff" opacity="0.9"/>',
    ]
    return W, H, [("body", body), ("led", led)]

# ---------------------------------------------------------------- keyboard
ROWS = [
    [1, 0.5, 1, 1, 1, 1, 0.25, 1, 1, 1, 1, 0.25, 1, 1, 1, 1],
    [1] * 13 + [2],
    [1.5] + [1] * 12 + [1.5],
    [1.75] + [1] * 11 + [2.25],
    [2.25] + [1] * 10 + [2.75],
    [1.25, 1.25, 1.25, 6.25, 1.25, 1.25, 1.25, 1.25],
]

def keyboard():
    W, H = 240, 100
    # Plate inside the case; six rows fill it exactly.
    px, py, pw, ph = 12, 19, 216, 66
    u = pw / 15
    pitch = ph / 6
    case = [
        '<rect x="5" y="12" width="230" height="82" rx="9" fill="url(#frame)" stroke="#3b414b" stroke-width="1"/>',
        '<path d="M13 13.5 H227" stroke="#4b515b" stroke-width="1"/>',
    ]
    body = []
    under = [f'<rect x="{px-1}" y="{py-1}" width="{pw+2}" height="{ph+2}" rx="3" fill="#fff" opacity="0.5"/>']
    over = []
    for r, row in enumerate(ROWS):
        x = px
        y = py + r * pitch
        for w in row:
            if w in (0.5, 0.25):  # gap in the function row
                x += w * u
                continue
            kw = w * u
            g = 1.6  # gap that lets the underglow through
            body.append(f'<rect x="{x+g:.1f}" y="{y+g:.1f}" width="{kw-2*g:.1f}" height="{pitch-2*g:.1f}" rx="1.8" fill="#111317"/>')
            body.append(f'<rect x="{x+g+0.9:.1f}" y="{y+g+0.5:.1f}" width="{kw-2*g-1.8:.1f}" height="{pitch-2*g-2.2:.1f}" rx="1.4" fill="url(#cap)"/>')
            x += kw
    over.append('<rect x="16" y="89" width="208" height="2" rx="1" fill="#fff"/>')
    return W, H, [("body", case), ("led", under), ("body", body), ("led", over)]

# ---------------------------------------------------------------- motherboard
def motherboard():
    W, H = 120, 120
    body = [
        '<rect x="6" y="4" width="108" height="112" rx="4" fill="#1b2420" stroke="#4a5a52" stroke-width="1"/>',
        # traces
        *[f'<path d="M{20+i*7} 100 V{86-i%3*4} H{30+i*7}" stroke="#1d2b24" stroke-width="1" fill="none"/>' for i in range(8)],
        # rear I/O shroud
        '<path d="M8 6 H30 V40 L24 46 H8 Z" fill="url(#spreader)" stroke="#4b515b" stroke-width="0.8"/>',
        # VRM heatsinks
        '<path d="M32 6 H66 V16 L62 20 H36 L32 16 Z" fill="url(#spreader)" stroke="#4b515b" stroke-width="0.8"/>',
        *[f'<rect x="{36+i*5}" y="9" width="2.4" height="8" rx="0.8" fill="#15181c"/>' for i in range(6)],
        '<path d="M8 48 H18 V66 H8 Z" fill="url(#spreader)" stroke="#4b515b" stroke-width="0.8"/>',
        # CPU socket with retention frame
        '<rect x="34" y="24" width="30" height="30" rx="2" fill="url(#metal)"/>',
        '<rect x="38" y="28" width="22" height="22" rx="1" fill="#2a2f37"/>',
        '<rect x="41" y="31" width="16" height="16" fill="#1a1d22"/>',
        # DIMM slots
        *[f'<rect x="{72+i*6}" y="8" width="3.6" height="50" rx="0.8" fill="#24282f" stroke="#3b414b" stroke-width="0.5"/>' for i in range(4)],
        # PCIe slots, the top one steel-armoured
        '<rect x="12" y="64" width="62" height="5" rx="1" fill="url(#metal)"/>',
        '<rect x="12" y="78" width="62" height="4" rx="1" fill="#24282f" stroke="#3b414b" stroke-width="0.5"/>',
        # M.2 heatsink
        '<rect x="22" y="70.5" width="44" height="6" rx="1.5" fill="#2b3038" stroke="#4b515b" stroke-width="0.5"/>',
        # chipset heatsink
        '<path d="M80 72 H110 V106 L104 112 H80 Z" fill="url(#spreader)" stroke="#4b515b" stroke-width="0.8"/>',
        '<rect x="86" y="80" width="18" height="18" rx="2" fill="#15181c"/>',
        # 24-pin power
        '<rect x="104" y="24" width="7" height="30" rx="1" fill="#1a1d22" stroke="#3b414b" stroke-width="0.5"/>',
    ]
    led = [
        '<path d="M26 9 V38 L21 43 H10" stroke="#fff" stroke-width="3" stroke-linecap="round" stroke-linejoin="round" fill="none"/>',
        '<path d="M26 9 V38 L21 43 H10" stroke="#fff" stroke-width="8" stroke-linecap="round" stroke-linejoin="round" fill="none" opacity="0.15"/>',
        '<rect x="89" y="83" width="12" height="12" rx="1.5" fill="#fff" opacity="0.9"/>',
        '<path d="M83 109 H103 L108 104 V76" stroke="#fff" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" fill="none"/>',
    ]
    return W, H, [("body", body), ("led", led)]

# ---------------------------------------------------------------- mouse
def mouse():
    W, H = 120, 120
    shell = "M60 6 C85 6 97 30 97 56 C97 92 83 114 60 114 C37 114 23 92 23 56 C23 30 35 6 60 6 Z"
    glow = [f'<path d="{shell}" fill="none" stroke="#fff" stroke-width="7" opacity="0.18"/>']
    body = [
        f'<path d="{shell}" fill="url(#shroud)" stroke="#3b414b" stroke-width="1"/>',
        '<path d="M60 7 V46" stroke="#0b0d10" stroke-width="1.6"/>',
        '<path d="M24 47 Q60 54 96 47" stroke="#0b0d10" stroke-width="1.6" fill="none"/>',
        '<path d="M36 14 C44 9 52 8 58 8 V44 Q42 46 26 44 C27 30 30 20 36 14 Z" fill="#30353d" opacity="0.5"/>',
        # side buttons
        '<rect x="22" y="54" width="4" height="10" rx="1.5" fill="#2b3038" stroke="#4b515b" stroke-width="0.5"/>',
        '<rect x="22" y="66" width="4" height="10" rx="1.5" fill="#2b3038" stroke="#4b515b" stroke-width="0.5"/>',
        # wheel
        '<rect x="54" y="16" width="12" height="22" rx="6" fill="#0b0d10" stroke="#4b515b" stroke-width="0.6"/>',
        *[f'<path d="M56 {19+i*3} H64" stroke="#2b3038" stroke-width="1"/>' for i in range(6)],
    ]
    led = [
        '<rect x="58.5" y="18" width="3" height="18" rx="1.5" fill="#fff"/>',
        # palm logo: three canopy panels
        '<path d="M51 88 A9 9 0 0 1 69 88 Q64.5 85 60 88 Q55.5 85 51 88 Z" fill="#fff"/>',
        '<path d="M34 100 Q60 116 86 100" stroke="#fff" stroke-width="2" fill="none" stroke-linecap="round"/>',
    ]
    return W, H, [("led", glow), ("body", body), ("led", led)]

# ---------------------------------------------------------------- headset
def headset():
    W, H = 120, 120
    body = [
        # headband
        '<path d="M22 64 C20 20 100 20 98 64" stroke="#16191d" stroke-width="11" fill="none" stroke-linecap="round"/>',
        '<path d="M22 64 C20 20 100 20 98 64" stroke="url(#shroud)" stroke-width="8" fill="none" stroke-linecap="round"/>',
        '<path d="M30 34 C46 22 74 22 90 34" stroke="#3b414b" stroke-width="1" fill="none"/>',
        # sliders
        '<rect x="17" y="50" width="8" height="16" rx="2" fill="url(#metal)"/>',
        '<rect x="95" y="50" width="8" height="16" rx="2" fill="url(#metal)"/>',
        # ear cups
        '<rect x="8" y="60" width="28" height="44" rx="13" fill="url(#shroud)" stroke="#3b414b" stroke-width="1"/>',
        '<rect x="84" y="60" width="28" height="44" rx="13" fill="url(#shroud)" stroke="#3b414b" stroke-width="1"/>',
        '<rect x="13" y="66" width="18" height="32" rx="9" fill="#1b1e23"/>',
        '<rect x="89" y="66" width="18" height="32" rx="9" fill="#1b1e23"/>',
        # mic boom
        '<path d="M14 98 C14 112 30 114 42 108" stroke="#1b1e23" stroke-width="4" fill="none" stroke-linecap="round"/>',
        '<circle cx="44" cy="107" r="3.4" fill="#2b3038" stroke="#4b515b" stroke-width="0.6"/>',
    ]
    led = [
        '<rect x="13" y="66" width="18" height="32" rx="9" fill="none" stroke="#fff" stroke-width="2"/>',
        '<rect x="89" y="66" width="18" height="32" rx="9" fill="none" stroke="#fff" stroke-width="2"/>',
        '<rect x="11" y="64" width="22" height="36" rx="11" fill="none" stroke="#fff" stroke-width="5" opacity="0.15"/>',
        '<rect x="87" y="64" width="22" height="36" rx="11" fill="none" stroke="#fff" stroke-width="5" opacity="0.15"/>',
        '<circle cx="44" cy="107" r="1.4" fill="#fff"/>',
    ]
    return W, H, [("body", body), ("led", led)]

# ---------------------------------------------------------------- LED strip (also case / unknown)
def strip():
    W, H = 240, 110
    body = [
        # wires and connector
        '<path d="M2 52 C10 52 10 58 18 58" stroke="#b33a3a" stroke-width="1.6" fill="none"/>',
        '<path d="M2 56 C10 56 10 60 18 60" stroke="#3a7a4a" stroke-width="1.6" fill="none"/>',
        '<path d="M2 60 C10 60 10 62 18 62" stroke="#3a5ab3" stroke-width="1.6" fill="none"/>',
        '<rect x="16" y="50" width="12" height="18" rx="2" fill="#e9ebee" opacity="0.85"/>',
        # flexible PCB in a silicone sleeve
        '<rect x="26" y="46" width="208" height="26" rx="6" fill="#d8dce2" opacity="0.10"/>',
        '<rect x="28" y="50" width="204" height="18" rx="3" fill="#16191d" stroke="#3b414b" stroke-width="0.8"/>',
        *[f'<path d="M{48+i*20} 51 V67" stroke="#2c3036" stroke-width="0.6" stroke-dasharray="1.5 1.5"/>' for i in range(9)],
    ]
    chips = []
    glow = []
    for i in range(10):
        x = 32 + i * 20
        body.append(f'<rect x="{x}" y="53" width="12" height="12" rx="1.5" fill="#e3e6ea"/>')
        chips.append(f'<rect x="{x+1.5}" y="54.5" width="9" height="9" rx="1.2" fill="#fff"/>')
        glow.append(f'<circle cx="{x+6}" cy="59" r="11" fill="#fff" opacity="0.14"/>')
    return W, H, [("led", glow), ("body", body), ("led", chips)]

DEVICES = {"gpu": gpu, "ram": ram, "fan": fan, "keyboard": keyboard, "motherboard": motherboard, "mouse": mouse, "headset": headset, "strip": strip}

def svg(W, H, layers, led_fill, extra_defs=""):
    parts = [f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {W} {H}" width="{W}" height="{H}"><defs>{DEFS}{extra_defs}</defs>']
    for kind, items in layers:
        inner = "".join(items)
        if kind == "led":
            # Emulate the app's tint: keep each shape's alpha, replace its colour.
            inner = inner.replace('fill="#fff"', f'fill="{led_fill}"').replace('stroke="#fff"', f'stroke="{led_fill}"')
        parts.append(f"<g>{inner}</g>")
    parts.append("</svg>")
    return "".join(parts)

if __name__ == "__main__":
    # Writes the layer files the app loads (app/ui/devices). With --preview it also
    # writes whole-device SVGs in three lighting states, for checking by eye.
    OUT.mkdir(parents=True, exist_ok=True)
    states = {
        "rainbow": ('url(#live)', '<linearGradient id="live" gradientUnits="userSpaceOnUse" x1="0" y1="0" x2="{W}" y2="0">'
                    '<stop offset="0" stop-color="#ff3d6e"/><stop offset="0.35" stop-color="#b44dff"/>'
                    '<stop offset="0.7" stop-color="#2f8bff"/><stop offset="1" stop-color="#22e0c8"/></linearGradient>'),
        "static": ("#ff8a2a", ""),
        "off": ("#2a2e35", ""),
    }
    for name, fn in DEVICES.items():
        W, H, layers = fn()
        for i, (kind, items) in enumerate(layers):
            (OUT / f"{name}.{i}.{kind}.svg").write_text(svg(W, H, [(kind, items)], "#fff"))
        if "--preview" in sys.argv:
            for st, (fill, d) in states.items():
                (OUT / f"{name}-{st}.svg").write_text(svg(W, H, layers, fill, d.replace("{W}", str(W))))
        print(name, [k for k, _ in layers])
