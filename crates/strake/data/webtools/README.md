# WebTools' Video Overlay widgets

`video_overlay_palette.json` holds the widgets ArduPilot's Video Overlay WebTool comes with. It
is `VideoOverlay/Default_Palette.json`, copied unchanged from WebTools at commit
3e58f09a3bb01bae2160f170f41a16a75239057c (2026-12-19, <https://github.com/ArduPilot/WebTools>).
WebTools is licensed under the GNU General Public License v3; so is this file.

A layout file of the web tool holds each widget's own script. Strake never runs these scripts:
it writes them into the layouts it saves for WebTools (**Overlay → Save for WebTools…**), and
knows a stock widget in one it opens by its script's SHA-256.

To refresh it, copy the file again and update the commit above. A test then names any script
whose hash is missing from `KNOWN` in `crates/strake/src/video/webtools.rs`. Add the new hash
and keep the old ones, so layouts saved before still open.
