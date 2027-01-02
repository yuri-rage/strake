#!/usr/bin/env bash
# Retake the README screenshots (docs/img/screenshot*.png) and the manual's pictures from the app.
#
#   scripts/screenshots.sh [1|2|3|docs|NAME ...]     (1 2 3 when none are named)
#
# Two are taken at a time; set JOBS for more or fewer. Every window has to stay on screen: one
# scrolled out of view may not be drawn.
#
# Needs:
# - the sample logs in sample-logs/ (git-ignored; set LOGS to look elsewhere):
#   ardupilot-sitl/strake-fence-rally-sitl.BIN, ardupilot-sitl/00000007.BIN (a SITL plane),
#   copter_4.6_matekh743_bdshot_62mb.bin and copter-4.7.3-log77.bin (roll and yaw chirps);
# - a release build (built here if missing; set STRAKE_BIN to use another);
# - niri, to size the window (other window managers: size it by hand, 1711×1402, within
#   the screenshot delay);
# - python3 with Pillow to crop the pictures (or nix, to fetch it);
# - network access for map and terrain tiles.
#
# The pictures use the GitHub theme (dark), to sit well on GitHub's pages; set
# THEME_FAMILY (catppuccin, github, gruvbox, nord, dracula, onedark) for another.
#
# Each run gets a scratch XDG_DATA_HOME with the settings and layout below, so your own
# settings are never read or changed. The STRAKE_* variables are described in
# docs/development.md.
set -euo pipefail

repo=$(cd "$(dirname "$0")/.." && pwd)
logs=${LOGS:-$repo/sample-logs}
bin=${STRAKE_BIN:-$repo/target/release/strake}
out=$repo/docs
sitl=$logs/ardupilot-sitl/strake-fence-rally-sitl.BIN
copter=$logs/copter_4.6_matekh743_bdshot_62mb.bin

family=${THEME_FAMILY:-github}

[ -x "$bin" ] || cargo build --release -p strake --manifest-path "$repo/Cargo.toml"

# Settings: satellite map, terrain on, green HUD, feet and knots; no update checks.
SETTINGS='(recent:[],custom_dialect_dir:None,check_dialect_updates:false,dismissed_dialect:None,check_app_updates:false,dismissed_app_release:None,map_provider:Satellite,show_modes:true,show_events:false,show_text_markers:false,show_param_markers:true,theme:Dark,clock:Local,terrain:(show:true,elevation:Terrarium,imagery:Satellite,wireframe:false,hud:true),hud:(color:Green,brightness:1.3),log_finder_dir:None,units:(length:FeetNm,speed:Knots))'
# The Review layout: plot and Map / 3D view / HUD over Events & messages, Fields at the right.
LAYOUT='(surfaces:[Main((nodes:[Horizontal((rect:(min:(x:0.0,y:25.0),max:(x:1711.0,y:1402.0)),fraction:0.8594195,fully_collapsed:false,collapsed_leaf_count:0)),Vertical((rect:(min:(x:0.0,y:25.0),max:(x:1470.0,y:1402.0)),fraction:0.62,fully_collapsed:false,collapsed_leaf_count:0)),Leaf((rect:(min:(x:1471.0,y:25.0),max:(x:1711.0,y:1402.0)),viewport:(min:(x:1471.0,y:49.0),max:(x:1711.0,y:1402.0)),tabs:[Browser],active:(0),scroll:0.0,collapsed:false,tab_bar_hidden:false)),Horizontal((rect:(min:(x:0.0,y:25.0),max:(x:1470.0,y:878.0)),fraction:0.6,fully_collapsed:false,collapsed_leaf_count:0)),Leaf((rect:(min:(x:0.0,y:879.0),max:(x:1470.0,y:1402.0)),viewport:(min:(x:0.0,y:903.0),max:(x:1470.0,y:1402.0)),tabs:[Messages,Params,Info],active:(0),scroll:0.0,collapsed:false,tab_bar_hidden:false)),Empty,Empty,Leaf((rect:(min:(x:0.0,y:25.0),max:(x:882.0,y:878.0)),viewport:(min:(x:0.0,y:49.0),max:(x:882.0,y:878.0)),tabs:[Plot(id:1,title:\"Plot 1\")],active:(0),scroll:0.0,collapsed:false,tab_bar_hidden:false)),Leaf((rect:(min:(x:883.0,y:25.0),max:(x:1470.0,y:878.0)),viewport:(min:(x:883.0,y:49.0),max:(x:1470.0,y:878.0)),tabs:[Map,View3D,Hud],active:(0),scroll:0.0,collapsed:false,tab_bar_hidden:false)),Empty,Empty,Empty,Empty,Empty,Empty],focused_node:Some((7)),collapsed:false,collapsed_leaf_count:0))],focused_surface:Some((0)))'
# HUD and 3D view side by side, each 783 px wide in a 1778 px window, over the plot.
LAYOUT_HUD_3D=${LAYOUT//tabs:\[Plot(id:1,title:\\\"Plot 1\\\")\]/tabs:[Hud]}
LAYOUT_HUD_3D=${LAYOUT_HUD_3D//tabs:\[Map,View3D,Hud\]/tabs:[View3D]}
LAYOUT_HUD_3D=${LAYOUT_HUD_3D//tabs:\[Messages,/tabs:[Plot(id:1,title:\\\"Plot 1\\\"),Messages,}
LAYOUT_HUD_3D=${LAYOUT_HUD_3D//fraction:0.62,/fraction:0.4,}
LAYOUT_HUD_3D=${LAYOUT_HUD_3D//fraction:0.6,/fraction:0.5095,}

# shot OUT WIDTH LAYOUT LOG: one screenshot run (STRAKE_* from the caller's environment).
# An empty LAYOUT means a new user's window: default settings (but no update checks, whose
# notices would land in the picture) and the workspace's default arrangement.
shot() {
    local png=$1 width=$2 layout=$3 log=$4 d pid id="" settings=$SETTINGS
    d=$(mktemp -d)
    mkdir -p "$d/strake" "$d/config"
    # Opened through a link in the scratch folder, so Info shows no path from this machine.
    ln -s "$log" "$d/${log##*/}"
    if [ -n "$layout" ]; then
        printf '{\n    "layout": "%s",\n    "settings": "%s",\n    "workspace": "Some(Review)",\n}\n' \
            "$layout" "$settings" >"$d/strake/app.ron"
    else
        settings="(check_dialect_updates:false,check_app_updates:false${FINDER:+,log_finder_dir:Some(\\\"$FINDER\\\")}${PANES:+,panes:$PANES})"
        printf '{\n    "settings": "%s",\n}\n' "$settings" >"$d/strake/app.ron"
    fi
    # The scratch config folder keeps your saved workspaces and presets out of the menus.
    env XDG_DATA_HOME="$d" XDG_CONFIG_HOME="$d/config" ${layout:+STRAKE_LAYOUT=saved} STRAKE_SCREENSHOT="$png" \
        STRAKE_THEME_FAMILY="$family" \
        STRAKE_SCREENSHOT_DELAY=${DELAY:-20} "$bin" "$d/${log##*/}" >/dev/null 2>&1 &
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
        STRAKE_MAP=follow,zoom=17.86 shot "$out/img/screenshot.png" 1711 "$LAYOUT" "$sitl"
}

# 2: Tools → Spectrum. Batch gyro before filtering; spectrum held over a hover, notch edited to
# two harmonics.
two() {
    STRAKE_WORKSPACE=spectrum STRAKE_CLOCK=boot STRAKE_SERIES="ISBG[0].GyrX ISBG[0].GyrY ISBG[0].GyrZ" \
        STRAKE_TITLE="IMU 0 gyro, before filtering" STRAKE_CURSOR=160 STRAKE_VIEW=159.346,160.352 \
        STRAKE_SPECTRUM="db,rpm,sim,hold=154.076:171.998,hmncs=3" \
        shot "$out/img/screenshot2.png" 1711 "${LAYOUT//,Hud\]/]}" "$copter"  # HUD isn't in this workspace
}

# 3: HUD and 3D view over terrain, the 3D view following the copter close up (chase),
# cropped to the two panes.
three() {
    STRAKE_CLOCK=boot STRAKE_CURSOR=180 STRAKE_TERRAIN=terrarium,satellite STRAKE_3D=200,12,1.0,1,ground,chase \
        shot "$out/img/screenshot3.png" 1778 "$LAYOUT_HUD_3D" "$sitl"
    crop "$out/img/screenshot3.png" 0 25 1537 576
}

# Pictures for the manual in docs/ (docs/img/NAME.png), by name, as a new user sees the app:
# default settings and layout. Map pictures use SITL logs only, so no real flying site ends up
# in the repo.
img=$out/img
docs_shots=(review ruler param-badge save-workspace map-plans vertical-profile view3d-plane events params params-edit rows xy pid campbell analytic-tune analytic-tune-plane magfit finder info)

docs_shot() {
    mkdir -p "$img"
    local png=$img/$1.png
    case $1 in
        review)  # A new user's window: the Review workspace, one plot, the cursor in AUTO.
            STRAKE_SERIES="ATT.DesRoll ATT.Roll" STRAKE_CURSOR=200 shot "$png" 1711 "" "$sitl" ;;
        ruler)  # A/B ruler over the steady part of the takeoff climb (Δ/s is the climb rate), cropped to the plot.
            STRAKE_SERIES="CTUN.DAlt CTUN.Alt" STRAKE_CURSOR=60 STRAKE_VIEW=40,80 STRAKE_RULER=57,62 \
                shot "$png" 1711 "" "$sitl"
            crop "$png" 0 25 882 878 ;;
        param-badge)  # Pointing at the P badge where AUTO starts (WP_SPD changed): the plot's
            # foot and the badge's list of changes.
            STRAKE_SERIES="ATT.DesRoll ATT.Roll" STRAKE_CURSOR=200 STRAKE_POINTER=303,817 \
                shot "$png" 1711 "" "$sitl"
            crop "$png" 0 600 700 1000 ;;
        save-workspace)  # The Save workspace dialog over the Review workspace.
            STRAKE_SERIES="CTUN.DAlt CTUN.Alt" STRAKE_DIALOG=workspace shot "$png" 1711 "" "$sitl"
            crop "$png" 624 596 1088 802 ;;
        map-plans)  # Mission, fence and rally points in effect at the cursor.
            STRAKE_CURSOR=200 STRAKE_MAP=zoom=16.2 shot "$png" 1711 "" "$sitl"
            crop "$png" 883 25 1470 878 ;;
        vertical-profile)  # The SITL plane's climb and return in the map's vertical profile.
            STRAKE_CURSOR=120 STRAKE_MAP=profile shot "$png" 1711 "" "$sitl_plane"
            crop "$png" 883 25 1470 878 ;;
        view3d-plane)  # The SITL plane in the 3D view, chased in AUTO: the jet, its exhaust
            # glowing with the throttle. The 3D pane alone.
            STRAKE_CLOCK=boot STRAKE_CURSOR=60 STRAKE_TERRAIN=terrarium,satellite \
                STRAKE_3D=340,10,0.9,1,ground,chase shot "$png" 1778 "$LAYOUT_HUD_3D" "$sitl_plane"
            crop "$png" 785 25 1537 576 ;;
        events)  # Events & messages, following the cursor.
            STRAKE_CURSOR=125 shot "$png" 1711 "" "$sitl"
            crop "$png" 0 879 1470 1402 ;;
        params)  # Parameters changed during the log, at a cursor after the changes in AUTO.
            STRAKE_CURSOR=200 STRAKE_TAB=Parameters STRAKE_PARAMS=changed shot "$png" 1711 "" "$sitl"
            crop "$png" 0 879 1470 1260 ;;
        params-edit)  # New values noted for the roll gains, the pointer on a row without one.
            STRAKE_CURSOR=200 STRAKE_TAB=Parameters STRAKE_POINTER=480,1082 \
                STRAKE_PARAMS=filter=ATC_RAT_RLL,edit,new=ATC_RAT_RLL_P:0.11,new=ATC_RAT_RLL_I:0.11 \
                shot "$png" 1711 "" "$sitl"
            crop "$png" 0 879 1470 1260 ;;
        rows)  # Rows of one message, filtered.
            STRAKE_CURSOR=200 STRAKE_TAB=Rows STRAKE_ROWS="CMD" shot "$png" 1711 "" "$sitl"
            crop "$png" 0 879 1470 1402 ;;
        xy)  # XY plot of the horizontal magnetic field (it opens beside the map).
            STRAKE_CURSOR=200 STRAKE_TAB=XY STRAKE_XY="MAG.MagX;MAG.MagY" shot "$png" 1711 "" "$sitl"
            crop "$png" 883 25 1470 878 ;;
        pid)  # Tools → PID review on the Copter flight.
            STRAKE_WORKSPACE=pid STRAKE_SERIES="RATE.RDes RATE.R" \
                shot "$png" 1711 "" "$copter" ;;
        campbell)  # Tools → Spectrum, Campbell: the whole Copter flight, cropped to the pane.
            STRAKE_WORKSPACE=spectrum STRAKE_CLOCK=boot STRAKE_SPECTRUM="campbell,db" \
                STRAKE_SERIES="ISBG[0].GyrX" shot "$png" 1711 "" "$copter"
            crop "$png" 0 577 1470 1402 ;;
        analytic-tune-plane)  # Analytic Tune on the test log's fixed-wing roll chirp, the plot zoomed to it.
            PANES="(analytic_tune:(axis:Roll,view:RateOpen))" STRAKE_WORKSPACE="analytic tune" \
                STRAKE_CLOCK=boot STRAKE_SERIES="SIDP.rdes SIDP.r" STRAKE_VIEW=59.5,84.5 \
                shot "$png" 1711 "" "$plane_chirp" ;;
        analytic-tune)  # Tools → Analytic Tune on a yaw chirp: the open loop over the sweep.
            PANES="(analytic_tune:(axis:Yaw,view:RateOpen,plot_range_only:true))" STRAKE_WORKSPACE="analytic tune" \
                STRAKE_CLOCK=boot STRAKE_SERIES="RATE.YDes RATE.Y" STRAKE_VIEW=111,181.5 \
                shot "$png" 1711 "" "$chirp" ;;
        magfit)  # Tools → MAGFit on the SITL flight.
            STRAKE_WORKSPACE=magfit STRAKE_SERIES="MAG.MagX MAG.MagY MAG.MagZ" \
                shot "$png" 1711 "" "$sitl" ;;
        finder)  # Triage workspace over a folder of the public sample logs (links in a scratch folder).
            local dir
            dir=$(mktemp -d)
            for f in "${finder_logs[@]}"; do ln -s "$f" "$dir/"; done
            FINDER=$dir STRAKE_WORKSPACE=triage shot "$png" 1711 "" "$crash"
            rm -rf "$dir" ;;
        info)  # Info's health checks on a crash.
            STRAKE_TAB=Info STRAKE_SERIES="ATT.DesRoll ATT.Roll" shot "$png" 1711 "" "$crash"
            crop "$png" 0 879 1470 1402 ;;
        *) echo "unknown screenshot: $1 (1, 2, 3, docs or one of: ${docs_shots[*]})" >&2; exit 2 ;;
    esac
    echo "docs/img/$1.png"
}

crash=$logs/copter_4.2_guided_crash.bin
chirp=$logs/copter-4.7.3-log77.bin
plane_chirp=$repo/testdata/logs/plane-sysid.bin
sitl_plane=$logs/ardupilot-sitl/00000007.BIN
finder_logs=("$copter" "$crash" "$sitl" "$logs"/copter_3.3_px4v2_ekf_variance.bin
    "$logs"/plane_4.3_pixhawk6c_rtl.bin "$logs"/plane_4.4_fmuv3_fbwa_auto_mission.bin
    "$logs"/plane_4.7_matekh743_autotune_29mb.bin)

take() {
    case $1 in
        1) one ;;
        2) two ;;
        3) three ;;
        *) docs_shot "$1"; return ;;
    esac
    echo "docs/img/screenshot${1/1/}.png"
}

names=()
for n in "${@:-1 2 3}"; do
    for k in $n; do
        if [ "$k" = docs ]; then names+=("${docs_shots[@]}"); else names+=("$k"); fi
    done
done
failed=0
for k in "${names[@]}"; do
    while [ "$(jobs -rp | wc -l)" -ge "${JOBS:-2}" ]; do wait -n || failed=1; done
    take "$k" &
done
while [ -n "$(jobs -p)" ]; do wait -n || failed=1; done
[ "$failed" = 0 ] || { echo "Some pictures failed." >&2; exit 1; }

if command -v oxipng >/dev/null; then
    for k in "${names[@]}"; do
        case $k in [123]) png=screenshot${k/1/} ;; *) png=$k ;; esac
        oxipng -q -o 4 --strip safe "$out/img/$png.png"
    done
else
    echo "oxipng not found: the PNGs are not recompressed." >&2
fi
