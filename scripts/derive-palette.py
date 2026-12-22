#!/usr/bin/env python3
"""Derive a theme's series palette, by the method in docs/plot-colors.md.

For each of the eight palette slots (blue, peach, teal, yellow, pink, green, mauve, red),
start from the theme's own accent in that family and search its hue (the accent's angle,
or up to 12 degrees off it: peach only toward yellow and red only toward pink, so the two
stay apart where a theme's orange and red are close), its OKLCH lightness (inside the band) and the most chroma
the sRGB gamut allows (up to a cap), so that:

- every color clears the contrast floor on the theme's plot background (WCAG);
- every color keeps chroma >= 0.10 (it reads as a color, not gray);
- neighbors in slot order stay apart under simulated protanopia and deuteranopia
  (Machado, Oliveira & Fernandes 2009, severity 1), at least 8 (OKLab x 100);
- the closest pair under normal vision is as far apart as possible.

Lightness stays within 0.10 of the accent's own (clamped to the band), so yellow stays
bright and blue deep, as in the theme.

The slot order is fixed (flight modes use slots by family), so it is not searched.

    scripts/derive-palette.py            # every theme below, as Rust arrays
    scripts/derive-palette.py gruvbox    # one family

The test `palette_meets_its_design_checks` (crates/strake/src/util.rs) re-measures the
result; this script only finds it.
"""

import math
import random
import sys

SLOTS = ["blue", "peach", "teal", "yellow", "pink", "green", "mauve", "red"]

# family -> variant -> (plot background, accents in slot order)
THEMES = {
    "github": {
        "dark": ("#010409", ["#58a6ff", "#ffa657", "#39c5cf", "#e3b341", "#f778ba", "#3fb950", "#bc8cff", "#ff7b72"]),
        "light": ("#ffffff", ["#0969da", "#bc4c00", "#1b7c83", "#9a6700", "#bf3989", "#1a7f37", "#8250df", "#cf222e"]),
    },
    "gruvbox": {
        # Gruvbox has no mauve, and its blue is a teal: Catppuccin's stand in.
        "dark": ("#1d2021", ["#89b4fa", "#fe8019", "#8ec07c", "#fabd2f", "#d3869b", "#b8bb26", "#cba6f7", "#fb4934"]),
        "light": ("#f9f5d7", ["#1e66f5", "#af3a03", "#427b58", "#b57614", "#8f3f71", "#79740e", "#8839ef", "#9d0006"]),
    },
    "nord": {
        # Nord has no pink: Catppuccin's stands in. Light is Nord's Snow Storm background.
        "dark": ("#272c36", ["#81a1c1", "#d08770", "#8fbcbb", "#ebcb8b", "#f5c2e7", "#a3be8c", "#b48ead", "#bf616a"]),
        "light": ("#eceff4", ["#5e81ac", "#d08770", "#8fbcbb", "#ebcb8b", "#ea76cb", "#a3be8c", "#b48ead", "#bf616a"]),
    },
    "dracula": {
        # Dracula has no blue: Catppuccin's stands in. Light is Dracula's own Alucard.
        "dark": ("#21222c", ["#89b4fa", "#ffb86c", "#8be9fd", "#f1fa8c", "#ff79c6", "#50fa7b", "#bd93f9", "#ff5555"]),
        "light": ("#fffbeb", ["#1e66f5", "#a34d14", "#036a96", "#846e15", "#a3144d", "#14710a", "#644ac9", "#cb3a2a"]),
    },
    "onedark": {
        # One Dark has no pink: Catppuccin's stands in. Light is Atom's One Light.
        "dark": ("#21252b", ["#61afef", "#d19a66", "#56b6c2", "#e5c07b", "#f5c2e7", "#98c379", "#c678dd", "#e06c75"]),
        "light": ("#fafafa", ["#4078f2", "#986801", "#0184bc", "#c18401", "#ea76cb", "#50a14f", "#a626a4", "#e45649"]),
    },
}

# variant -> (lightness band searched, chroma cap, contrast floor)
LIMITS = {"dark": ((0.52, 0.69), 0.17, 3.5), "light": ((0.49, 0.69), 0.24, 3.0)}

PROTAN = [[0.152286, 1.052583, -0.204868], [0.114503, 0.786281, 0.099216], [-0.003882, -0.048116, 1.051998]]
DEUTAN = [[0.367322, 0.860646, -0.227968], [0.280085, 0.672501, 0.047413], [-0.011820, 0.042940, 0.968881]]


def hex_rgb(h):
    h = h.lstrip("#")
    return tuple(int(h[i : i + 2], 16) for i in (0, 2, 4))


def lin(c):
    v = c / 255.0
    return v / 12.92 if v <= 0.04045 else ((v + 0.055) / 1.055) ** 2.4


def gamma(v):
    return 12.92 * v if v <= 0.0031308 else 1.055 * v ** (1 / 2.4) - 0.055


def oklab(rgb_lin):
    r, g, b = rgb_lin
    l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b) ** (1 / 3)
    m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b) ** (1 / 3)
    s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b) ** (1 / 3)
    return (
        0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
        1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
        0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
    )


def oklab_to_lin(L, a, b):
    l = (L + 0.3963377774 * a + 0.2158037573 * b) ** 3
    m = (L - 0.1055613458 * a - 0.0638541728 * b) ** 3
    s = (L - 0.0894841775 * a - 1.2914855480 * b) ** 3
    return (
        4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
        -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
        -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s,
    )


def lch_rgb(L, C, h):
    """8-bit sRGB for OKLCH, or None outside the gamut."""
    a, b = C * math.cos(math.radians(h)), C * math.sin(math.radians(h))
    v = oklab_to_lin(L, a, b)
    if any(x < -1e-6 or x > 1 + 1e-6 for x in v):
        return None
    return tuple(round(max(0.0, min(1.0, gamma(max(0.0, x)))) * 255) for x in v)


def hue_of(h):
    L, a, b = oklab(tuple(lin(c) for c in hex_rgb(h)))
    return math.degrees(math.atan2(b, a)) % 360


def lum(rgb):
    r, g, b = (lin(c) for c in rgb)
    return 0.2126 * r + 0.7152 * g + 0.0722 * b


def contrast(a, b):
    x, y = lum(a), lum(b)
    return (max(x, y) + 0.05) / (min(x, y) + 0.05)


def sim(rgb, m):
    v = [lin(c) for c in rgb]
    return tuple(min(1.0, max(0.0, row[0] * v[0] + row[1] * v[1] + row[2] * v[2])) for row in m)


def de(p, q):
    return 100 * math.dist(p, q)


SHIFTS = {"peach": (0, 6, 12), "red": (-12, -6, 0)}


def candidates(slot, accent, bg, variant):
    (lo, hi), cap, floor = LIMITS[variant]
    hue = hue_of(accent)
    # Near the accent's own lightness (yellow stays bright, blue deep), inside the band.
    acc_l = oklab(tuple(lin(c) for c in hex_rgb(accent)))[0]
    lo, hi = max(lo, min(hi, acc_l) - 0.10), min(hi, max(lo, acc_l) + 0.10)
    out = []
    for dh in SHIFTS.get(slot, (-12, -6, 0, 6, 12)):
        h = (hue + dh) % 360
        L = lo
        while L <= hi + 1e-9:
            # The most chroma in gamut, up to the cap.
            c_lo, c_hi = 0.0, cap
            if lch_rgb(L, cap, h) is None:
                for _ in range(30):
                    mid = (c_lo + c_hi) / 2
                    if lch_rgb(L, mid, h) is None:
                        c_hi = mid
                    else:
                        c_lo = mid
                C = c_lo
            else:
                C = cap
            rgb = lch_rgb(L, C, h)
            if rgb and C >= 0.10 and contrast(rgb, bg) >= floor:
                lab = oklab(tuple(lin(c) for c in rgb))
                # The 8-bit color's own chroma, as the test measures it.
                if math.hypot(lab[1], lab[2]) >= 0.10:
                    out.append(
                        {
                            "rgb": rgb,
                            "lab": lab,
                            "protan": oklab(sim(rgb, PROTAN)),
                            "deutan": oklab(sim(rgb, DEUTAN)),
                        }
                    )
            L += 0.01
    return out


def score(pick):
    worst = min(de(pick[i]["lab"], pick[j]["lab"]) for i in range(8) for j in range(i + 1, 8))
    cvd = min(min(de(a["protan"], b["protan"]), de(a["deutan"], b["deutan"])) for a, b in zip(pick, pick[1:]))
    # Neighbors under color-blind simulation must clear 8; then the closest pair counts.
    return (min(cvd, 8.0), worst, cvd)


def search(variant, bg_hex, accents, seed=1):
    bg = hex_rgb(bg_hex)
    cands = [candidates(slot, a, bg, variant) for slot, a in zip(SLOTS, accents)]
    for slot, c in zip(SLOTS, cands):
        if not c:
            sys.exit(f"{variant} {slot}: no color passes contrast and chroma on {bg_hex}")
    rng = random.Random(seed)
    best, best_s = None, None
    for _ in range(60):
        pick = [rng.choice(c) for c in cands]
        s = score(pick)
        improved = True
        while improved:
            improved = False
            for k in range(8):
                for cand in cands[k]:
                    trial = pick[:k] + [cand] + pick[k + 1 :]
                    t = score(trial)
                    if t > s:
                        pick, s, improved = trial, t, True
        if best_s is None or s > best_s:
            best, best_s = pick, s
    return best, best_s


def main():
    families = sys.argv[1:] or list(THEMES)
    for fam in families:
        for variant, (bg, accents) in THEMES[fam].items():
            pick, (_, worst, cvd) = search(variant, bg, accents)
            pairs = [(de(pick[i]["lab"], pick[j]["lab"]), SLOTS[i], SLOTS[j]) for i in range(8) for j in range(i + 1, 8)]
            close = ", ".join(f"{a}/{b} {d:.1f}" for d, a, b in sorted(pairs)[:3])
            name = f"{fam.upper()}_{variant.upper()}"
            print(f"/// {fam} {variant}: color-blind neighbors {cvd:.1f}; closest pairs {close} (on {bg}).")
            print(f"const {name}: [Color32; 8] = [")
            for slot, p in zip(SLOTS, pick):
                r, g, b = p["rgb"]
                print(f"    Color32::from_rgb(0x{r:02x}, 0x{g:02x}, 0x{b:02x}), // {slot}")
            print("];")


if __name__ == "__main__":
    main()
