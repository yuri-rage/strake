# Plot colors

How the series palette and the flight-mode colors were chosen, and how to check a change.
The colors are in `crates/strake/src/util.rs` (`PALETTE`, `PALETTE_LIGHT`, the other theme
families' palettes, `mode_color`).
The test `palette_meets_its_design_checks` in the same file re-measures them on every
`cargo test`.

## Method

Each color has one job: series colors tell series apart, and mode colors tell flight modes
apart. For that job, a palette has to pass these checks:

- **Lightness band:** OKLCH L 0.48–0.70 on dark and 0.43–0.78 on light. Lines that are too
  light (or too dark) on their background stop telling series apart.
- **Chroma floor:** OKLCH C ≥ 0.10. Below that, a color reads as gray.
- **Contrast:** at least 3:1 against the plot background (WCAG), for thin lines.
- **Separation:** distance in OKLab ×100 (ΔE).
  - With normal vision, every pair should be at least 15 apart.
  - Under simulated protanopia and deuteranopia (Machado, Oliveira & Fernandes 2009,
    severity 1), the target is at least 8. It applies to neighbors in palette order, since
    eight colors can't all stay that far apart for color-blind readers.
- **Fixed order, no cycling:** a new series takes the least-used color, earliest in palette
  order, so a removed series' color is free again. A ninth series repeats a color, drawn
  dashed, so it is never mistaken for the first.

The plot backgrounds are the ones the checks use: Catppuccin Mocha Crust (`#11111b`) for
dark, white for light.

## Series palette

The starting point was Catppuccin: the dark theme is Mocha and the light theme Latte. The
palette keeps one Catppuccin family per hue region (blue, peach, teal, yellow, pink, green,
mauve and red), so the eight colors spread around the color wheel. For each family and
theme, a search chose:

- the hue: Mocha's angle, Latte's, or the angle midway between;
- the lightness, inside the band. Dark-theme lightness is held at 0.59 or more and contrast
  at 4.35:1 or more, so thin lines stay bright on near-black. Light-theme lightness is held
  at 0.49–0.69, so peach doesn't turn brown and blue doesn't turn navy;
- the most chroma the sRGB gamut allows, up to 0.17 on dark and 0.24 on light.

The search chose these to make the closest pair as far apart as possible. A second search
then set the order (blue first) to keep neighbors apart for color-blind readers, and the
first three apart from one another.

| Slot | Family | Dark | Light |
|---|---|---|---|
| 1 | blue | `#457be4` | `#0159d3` |
| 2 | peach | `#cb5a02` | `#ae4103` |
| 3 | teal | `#06aeab` | `#01a292` |
| 4 | yellow | `#bd9106` | `#b68b05` |
| 5 | pink | `#bc51a6` | `#a80291` |
| 6 | green | `#4eb24a` | `#027905` |
| 7 | mauve | `#a57ef3` | `#af56fe` |
| 8 | red | `#ed647e` | `#fd3185` |

Results:

| | Dark | Light |
|---|---|---|
| Lightness band, chroma floor | pass | pass |
| Contrast on the plot background | ≥ 4.35:1 | ≥ 3.1:1 |
| Worst pair, normal vision (target ≥ 15) | 13.0 (pink / red) | 17.7 |
| Worst neighbors, color-blind simulation (target ≥ 8) | 16.0 | 13.0 |

The one shortfall is dark pink and red: 13.0 apart with normal vision, against a target of
15. Separating them further would mean either darker lines on the dark background or
leaving Catppuccin's hues. Legibility on near-black was weighed against that and kept.

The palette before 0.1.2 was Catppuccin's accents as they are. On the dark background they
sat at nearly one lightness (0.76–0.92), above the band, and half of them were below the
chroma floor. The closest neighbors were 2.1 apart under color-blind simulation, and 10.1
with normal vision. `series_color` maps those old colors, as saved layouts store them, to
the same family in today's palette. Sky becomes teal, and lavender becomes mauve.

## Other theme families

GitHub, Gruvbox, Nord, Dracula and One Dark each have their own palette, dark and light, so
plot lines match the theme around them. `scripts/derive-palette.py` derives them by the same
method, starting from each theme's own accents. Where a theme lacks a hue, Catppuccin's
stands in: Gruvbox's mauve and blue (its blue is a teal), Dracula's blue, and the pink of
Nord and One Dark.

Three of these have no light version of their own, so one was chosen:

- **Nord light** uses Nord's Snow Storm grays as the background and Polar Night as the text,
  as Nord's documentation suggests for light designs.
- **Dracula light** is Alucard, Dracula's official light version.
- **One Dark's light version** is Atom's One Light, its companion theme.

The search works as follows:

- the hue is the accent's angle or up to 12° off it (peach only toward yellow, red only
  toward pink, so the two stay apart where a theme's orange and red are close);
- the lightness is within 0.10 of the accent's own, inside the band, so a theme's bright
  yellow stays bright and its deep blue deep;
- chroma is the most the gamut allows, up to the same caps.

The search keeps neighbors at least 8 apart under color-blind simulation and makes the
closest pair as far apart as possible. The slot order is fixed, since flight modes use slots
by family. The plot backgrounds are each theme's darkest (or lightest) background:

| Theme | Plot background | Contrast floor | Closest pair, normal vision | Closest neighbors, color-blind |
|---|---|---|---|---|
| GitHub dark | `#010409` | 3.5:1 | 14.0 | 17.6 |
| GitHub light | `#ffffff` | 3.0:1 | 18.6 | 18.2 |
| Gruvbox dark | `#1d2021` | 3.5:1 | 10.8 | 8.7 |
| Gruvbox light | `#f9f5d7` | 3.0:1 | 15.6 | 10.5 |
| Nord dark | `#272c36` | 3.5:1 | 10.5 | 15.2 |
| Nord light | `#eceff4` | 3.0:1 | 14.1 | 15.2 |
| Dracula dark | `#21222c` | 3.5:1 | 15.1 | 12.5 |
| Dracula light | `#fffbeb` | 3.0:1 | 18.7 | 11.7 |
| One Dark | `#21252b` | 3.5:1 | 12.8 | 17.6 |
| One Light | `#fafafa` | 3.0:1 | 18.9 | 23.5 |

On these dark themes the contrast floor is 3.5:1, not Catppuccin's 4.35:1. Their backgrounds
are lighter than Mocha's Crust, so a 4.35:1 floor would push every line into a narrow, pale
band. Gruvbox and Nord are the tightest: their accents are muted and close in hue, so
keeping their look costs separation (Nord dark 10.5 at worst, pink and red; Gruvbox dark
10.8, teal and green; Nord light 14.1, the only light palette under 15).

Series store their slot's Catppuccin dark color, as before. `series_color` maps any family's
version of a slot, and the palette before 0.1.2, to the current family's color, so switching
themes keeps every series in its place.

The theme chrome of these families (text, links, warnings, errors) is checked by
`every_family_meets_text_contrast` in `theme.rs`: body text 7:1 on every background, and
hints, links, warnings and errors 4.5:1. Where a theme's own color missed, it was moved
toward white or black along its hue until it passed (Nord's comment gray and red, most of all).

## Flight-mode colors

Mode colors come from the same eight colors, so they pass the same checks. Modes with a
meaning keep a fixed family:

| Modes | Family |
|---|---|
| AUTO | green |
| RTL, SMART_RTL, QRTL, AUTO_RTL | red |
| LAND, QLAND | peach |
| GUIDED | mauve |
| LOITER, QLOITER, HOLD, POSHOLD | teal |
| MANUAL, STABILIZE, ACRO | neutral gray (Catppuccin Overlay 2) |

Any other mode hashes to blue, yellow or pink. Every band carries its mode's name, so two
modes that share a color still read apart.

On a plot, each mode's band has:

- a faint fill: 5% on dark, 3.5% on light, so lines stay clear over it;
- a 3 px strip of the mode's color along the top, 2 px apart from the next band's strip;
- the mode's name in the theme's text color.

The name is not drawn in the mode's color. At 11 px, colored text scores APCA Lc 32–49 on
the dark background, under the roughly 60 that small text needs. The text color scores 81.

The map, 3D view and KML export draw over map tiles or their own backgrounds, not a
theme's. They use the dark-theme version of each color, the brighter one, in both themes.

## Vehicle color

The vehicle on the map and in the 3D view defaults to lime yellow, `#ebfe16`
(235, 254, 22). Preferences can change it.

It is drawn over:

- satellite imagery (Esri), on the map and on the 3D terrain;
- street and topographic maps (OpenStreetMap, OpenTopoMap);
- the 3D view's own backgrounds: the dark and light themes and the sky;
- the track, in the flight-mode colors.

To measure these, 600 satellite and 77 street-map tiles from the tile cache were split into
8×8 pixel blocks, and each set was clustered into eight average colors (k-means). Each
candidate color was then scored by its smallest ΔE to any of them, taking the least of normal
vision, protanopia and deuteranopia, as for the plot palette. Its black outline adds
contrast that ΔE doesn't count.

| Check | Lime yellow `#ebfe16` | Old yellow `#ffdc00` |
|---|---|---|
| Satellite, closest cluster | 22.9 | 18.5 |
| Street maps, closest cluster | 13.6 | 12.0 |
| 3D backgrounds | 19.4 | 19.1 |
| Flight-mode colors | 24.0 | 17.5 |
| Contrast with the outline | 18.7:1 | 15.5:1 |

No color clears every background by much. Satellite ground is dark and street maps are
near white, so a light, saturated fill with a dark outline is the best compromise. Lime
yellow's yellow-green hue sits clear of both. Saved settings that hold the old yellow
default switch to lime yellow; any other saved color is kept.

To check a new candidate, run `cargo test -p strake vehicle_color_survey -- --ignored
--nocapture` (it reads the tile cache and takes several minutes in release), then change
`DEFAULT_COLOR` and run `vehicle_color_meets_its_design_checks`.

## Highlight color

Things that should stand out but aren't problems are blue: the **edited** badge, update notices,
and the names of parameters that differ from the default. Amber and red are kept for problems.
Each theme uses its own link color for this. The dark versions of Catppuccin, Nord and Dracula
use a stronger blue, since their link color was too close to their text, or to red for
color-blind readers.

In every theme, dark and light:

- highlighted text, and a badge's text on its fill, have a contrast of at least 4.5:1;
- the highlight is at least 12.9 (ΔE) from the theme's text, warning and error colors with
  normal vision, and at least 8 under simulated protanopia and deuteranopia.

`cargo test -p strake every_family_meets_text_contrast` checks both.

## Changing a color

For another family, edit its accents in `scripts/derive-palette.py`, run it, and paste the
arrays it prints into `util.rs`. For Catppuccin, edit `PALETTE` and `PALETTE_LIGHT` together.
Then run `cargo test -p strake palette_meets_its_design_checks`. The test measures lightness,
chroma, contrast and both kinds of separation. It fails with the pair or color that misses and
its numbers. Update the tables above to match.
