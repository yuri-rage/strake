#!/usr/bin/env bash
# Retake the README screenshots (docs/screenshot*.png) from the app itself.
#
#   scripts/screenshots.sh [1|2|3 ...]     (all three when none are named)
#
# Needs:
# - the sample logs in sample-logs/ (git-ignored; set LOGS to look elsewhere):
#   ardupilot-sitl/strake-fence-rally-sitl.BIN and copter_4.6_matekh743_bdshot_62mb.bin;
# - a release build (built here if missing);
# - niri, to size the window (other window managers: size it by hand, 1711×1402, within
#   the screenshot delay);
# - python3 with Pillow for the third picture's crop (or nix, to fetch it);
# - network access for map and terrain tiles.
#
# Each run gets a scratch XDG_DATA_HOME with the settings and layout below, so your own
# settings are never read or changed. The STRAKE_* variables are described in the README.
set -euo pipefail

repo=$(cd "$(dirname "$0")/.." && pwd)
logs=${LOGS:-$repo/sample-logs}
bin=$repo/target/release/strake
out=$repo/docs
sitl=$logs/ardupilot-sitl/strake-fence-rally-sitl.BIN
copter=$logs/copter_4.6_matekh743_bdshot_62mb.bin

[ -x "$bin" ] || cargo build --release -p strake --manifest-path "$repo/Cargo.toml"

# Settings: satellite map, terrain on, green HUD, feet and knots; no update checks.
SETTINGS='(recent:[],custom_dialect_dir:None,check_dialect_updates:false,dismissed_dialect:None,check_app_updates:false,dismissed_app_release:None,map_provider:Satellite,show_modes:true,show_events:false,show_text_markers:false,show_param_markers:true,theme:Dark,clock:Local,terrain:(show:true,elevation:Terrarium,imagery:Satellite,wireframe:false,hud:true),hud:(color:Green,brightness:1.3),log_finder_dir:None,vehicle_color:(75,129,177),units:(length:FeetNm,speed:Knots))'
# The Review layout: plot and Map / 3D view / HUD over Events & messages, Fields at the right.
LAYOUT='(surfaces:[Main((nodes:[Horizontal((rect:(min:(x:0.0,y:25.0),max:(x:1711.0,y:1402.0)),fraction:0.8594195,fully_collapsed:false,collapsed_leaf_count:0)),Vertical((rect:(min:(x:0.0,y:25.0),max:(x:1470.0,y:1402.0)),fraction:0.62,fully_collapsed:false,collapsed_leaf_count:0)),Leaf((rect:(min:(x:1471.0,y:25.0),max:(x:1711.0,y:1402.0)),viewport:(min:(x:1471.0,y:49.0),max:(x:1711.0,y:1402.0)),tabs:[Browser],active:(0),scroll:0.0,collapsed:false,tab_bar_hidden:false)),Horizontal((rect:(min:(x:0.0,y:25.0),max:(x:1470.0,y:878.0)),fraction:0.6,fully_collapsed:false,collapsed_leaf_count:0)),Leaf((rect:(min:(x:0.0,y:879.0),max:(x:1470.0,y:1402.0)),viewport:(min:(x:0.0,y:903.0),max:(x:1470.0,y:1402.0)),tabs:[Messages,Params,Info],active:(0),scroll:0.0,collapsed:false,tab_bar_hidden:false)),Empty,Empty,Leaf((rect:(min:(x:0.0,y:25.0),max:(x:882.0,y:878.0)),viewport:(min:(x:0.0,y:49.0),max:(x:882.0,y:878.0)),tabs:[Plot(id:1,title:\"Plot 1\")],active:(0),scroll:0.0,collapsed:false,tab_bar_hidden:false)),Leaf((rect:(min:(x:883.0,y:25.0),max:(x:1470.0,y:878.0)),viewport:(min:(x:883.0,y:49.0),max:(x:1470.0,y:878.0)),tabs:[Map,View3D,Hud],active:(0),scroll:0.0,collapsed:false,tab_bar_hidden:false)),Empty,Empty,Empty,Empty,Empty,Empty],focused_node:Some((7)),collapsed:false,collapsed_leaf_count:0))],focused_surface:Some((0)))'
# HUD and 3D view side by side, each 783 px wide in a 1778 px window, over the plot.
LAYOUT_HUD_3D=${LAYOUT//tabs:\[Plot(id:1,title:\\\"Plot 1\\\")\]/tabs:[Hud]}
LAYOUT_HUD_3D=${LAYOUT_HUD_3D//tabs:\[Map,View3D,Hud\]/tabs:[View3D]}
LAYOUT_HUD_3D=${LAYOUT_HUD_3D//tabs:\[Messages,/tabs:[Plot(id:1,title:\\\"Plot 1\\\"),Messages,}
LAYOUT_HUD_3D=${LAYOUT_HUD_3D//fraction:0.62,/fraction:0.4,}
LAYOUT_HUD_3D=${LAYOUT_HUD_3D//fraction:0.6,/fraction:0.5095,}

# shot OUT WIDTH LAYOUT LOG: one screenshot run (STRAKE_* from the caller's environment).
shot() {
    local png=$1 width=$2 layout=$3 log=$4 d pid id=""
    d=$(mktemp -d)
    mkdir -p "$d/strake"
    printf '{\n    "layout": "%s",\n    "settings": "%s",\n    "workspace": "Some(Review)",\n}\n' \
        "$layout" "$SETTINGS" >"$d/strake/app.ron"
    XDG_DATA_HOME=$d STRAKE_LAYOUT=saved STRAKE_SCREENSHOT=$png STRAKE_SCREENSHOT_DELAY=${DELAY:-20} \
        "$bin" "$log" >/dev/null 2>&1 &
    pid=$!
    if command -v niri >/dev/null; then
        for _ in $(seq 50); do
            sleep 0.2
            id=$(niri msg --json windows | python3 -c \
                "import json,sys; print(next((w['id'] for w in json.load(sys.stdin) if w['pid']==$pid), ''))")
            [ -n "$id" ] && break
        done
        [ -n "$id" ] && niri msg action set-window-width --id "$id" "$width"
    else
        echo "No niri: size the window to ${width}×1402 by hand." >&2
    fi
    wait "$pid" || true
    rm -rf "$d"
}

crop() { # crop PNG LEFT TOP RIGHT BOTTOM, in place
    local code="from PIL import Image; import sys; f=sys.argv[1]; Image.open(f).crop(tuple(map(int, sys.argv[2:]))).save(f)"
    if python3 -c 'import PIL' 2>/dev/null; then
        python3 -c "$code" "$@"
    else
        nix shell --impure --expr 'with import <nixpkgs> {}; python3.withPackages (p: [p.pillow])' -c python3 -c "$code" "$@"
    fi
}

# 1: review. Roll over the mission, UTC clock, the map following the vehicle.
one() {
    STRAKE_CLOCK=utc STRAKE_SERIES="ATT.DesRoll ATT.Roll" STRAKE_CURSOR=180 STRAKE_VIEW=100,349 \
        STRAKE_MAP=follow,zoom=17.86 shot "$out/screenshot.png" 1711 "$LAYOUT" "$sitl"
}

# 2: filter tuning. Batch gyro before filtering; spectrum held over a hover, notch edited to
# two harmonics.
two() {
    STRAKE_WORKSPACE=filter STRAKE_CLOCK=boot STRAKE_SERIES="ISBG[0].GyrX ISBG[0].GyrY ISBG[0].GyrZ" \
        STRAKE_TITLE="IMU 0 gyro, before filtering" STRAKE_CURSOR=160 STRAKE_VIEW=159.346,160.352 \
        STRAKE_SPECTRUM="db,rpm,sim,hold=154.076:171.998,hmncs=3" \
        shot "$out/screenshot2.png" 1711 "${LAYOUT//,Hud\]/]}" "$copter"  # HUD isn't in this workspace
}

# 3: HUD and 3D view over terrain, cropped to the two panes.
three() {
    STRAKE_CLOCK=boot STRAKE_CURSOR=180 STRAKE_TERRAIN=terrarium,satellite STRAKE_3D=15,16,1.2,2,ground \
        shot "$out/screenshot3.png" 1778 "$LAYOUT_HUD_3D" "$sitl"
    crop "$out/screenshot3.png" 0 25 1537 576
}

for n in "${@:-1 2 3}"; do
    for k in $n; do
        case $k in
            1) one ;;
            2) two ;;
            3) three ;;
            *) echo "unknown screenshot: $k (1, 2 or 3)" >&2; exit 2 ;;
        esac
        echo "docs/screenshot${k/1/}.png"
    done
done
if command -v oxipng >/dev/null; then
    oxipng -q -o 4 --strip safe "$out"/screenshot*.png
else
    echo "oxipng not found: the PNGs are not recompressed." >&2
fi
