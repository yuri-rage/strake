//! The vertical profile under the Map pane and the 3D view: the track's altitude over the ground below it, against the
//! distance flown, with the plots' cursor.
//!
//! It shows the distance flown in the log plots' time range, and zooming or panning it moves
//! them, as the analysis panes' plots over time do (`time_link`). A range is passed on only when
//! the user moved the profile this frame, never when it follows, so the two can't chase each
//! other.

use crate::plot_zoom::{box_zoomed, show_spanned, Scroll};
use crate::state::{AppState, LogId, LogKey};
use crate::terrain::source::Elevation;
use crate::units::Units;
use crate::util::{mode_color, Track};
use egui::{Color32, RichText, Stroke};
use egui_plot::{Line, Plot, PlotBounds, PlotPoint, PlotPoints, Points, VLine};

/// The least height shown, in meters, so noise on flat ground doesn't look like hills.
const MIN_HEIGHT: f64 = 20.0;

/// The least distance shown, in meters: a time range spent in one place has none.
const MIN_SPAN: f64 = 20.0;

/// How near the pointer, in points along the distance, a moment is looked for.
const REACH: f32 = 3.0;

/// The pane it is under, and how that draws the track, which the profile repeats.
pub struct Under<'a> {
    /// The pane: "map", "3d".
    pub pane: &'static str,
    /// Each track point's color, and what they were worked out for. `None`: by flight mode.
    pub colors: Option<(&'a [Color32], (String, bool))>,
    /// Show all of it again, heights too.
    pub fit: bool,
    /// Keep the vehicle in view when it is zoomed apart from the plots.
    pub follow: bool,
}

/// The moments pointed at, in the log's own time.
#[derive(Default)]
pub struct Pointed {
    pub hovered: Option<f64>,
    pub clicked: Option<f64>,
}

#[derive(Default)]
pub struct Profile {
    shape: Option<((LogKey, Elevation), Shape)>,
    drawn: Option<(DrawnKey, Vec<Run>)>,
    /// What the plot showed last frame.
    view: Option<View>,
}

/// The log and the units (distance, height) a view is of: one of others says nothing about it.
type ViewOf = (LogId, &'static str, &'static str);

#[cfg(test)]
impl Profile {
    /// The plot's ranges, in its units, and where it is, without its scales.
    pub(crate) fn shown(&self) -> (PlotBounds, egui::Rect) {
        let v = self.view.expect("drawn");
        (v.bounds, v.frame)
    }

    /// Whether the ground is drawn.
    pub(crate) fn has_ground(&self) -> bool {
        self.shape.as_ref().is_some_and(|(_, s)| !s.ground.is_empty())
    }
}

#[derive(Clone, Copy, PartialEq)]
struct View {
    of: ViewOf,
    bounds: PlotBounds,
    /// Where it was, without its scales.
    frame: egui::Rect,
    /// The axes that fit the data, rather than hold a range the user set.
    auto: egui::Vec2b,
}

/// The track and the ground under it, in meters.
struct Shape {
    /// The distance flown at each track point.
    dist: Vec<f64>,
    /// The ground's height and the distance it is at.
    ground: Vec<[f64; 2]>,
}

#[derive(PartialEq)]
struct DrawnKey {
    log: LogKey,
    colors: Option<(String, bool)>,
    /// The stretches a filter keeps.
    kept: Option<Vec<(u64, u64)>>,
    units: Units,
    dark: bool,
    /// The distance in view, and a pixel's size.
    view: [u64; 4],
}

/// A stretch of the track in one color.
struct Run {
    color: Color32,
    pts: Vec<PlotPoint>,
}

/// The distance over the ground at each track point, from its first. Jumps of 500 m or more
/// between points (a position reset) are left out, as in Info's distance.
fn distances(track: &Track) -> Vec<f64> {
    let mut sum = 0.0;
    (0..track.t.len())
        .map(|i| {
            if i > 0 {
                let dn = (track.lat[i] - track.lat[i - 1]) * 111_320.0;
                let de =
                    crate::util::dlon(track.lon[i - 1], track.lon[i]) * 111_320.0 * track.lat[i].to_radians().cos();
                let d = dn.hypot(de);
                if d < 500.0 {
                    sum += d;
                }
            }
            sum
        })
        .collect()
}

/// `v` at time `t`, between the samples at `ts`; `None` outside them.
fn value_at(ts: &[f64], v: &[f64], t: f64) -> Option<f64> {
    let i = ts.partition_point(|&x| x < t);
    if ts.get(i) == Some(&t) {
        return Some(v[i]);
    }
    if i == 0 || i >= ts.len() {
        return None;
    }
    let f = (t - ts[i - 1]) / (ts[i] - ts[i - 1]);
    Some(v[i - 1] + (v[i] - v[i - 1]) * f)
}

/// The track point at distance `x`, within `reach` of it (all in meters): of those, the one
/// nearest in altitude to `y`, so each moment of a climb on the spot can be pointed at.
fn nearest(dist: &[f64], alt: &[f64], x: f64, y: f64, reach: f64) -> Option<usize> {
    let a = dist.partition_point(|&d| d < x - reach);
    let b = dist.partition_point(|&d| d <= x + reach);
    if a == b {
        // Between two points far apart: the nearer one.
        return [a.checked_sub(1), Some(a).filter(|&i| i < dist.len())]
            .into_iter()
            .flatten()
            .min_by(|&i, &j| (dist[i] - x).abs().total_cmp(&(dist[j] - x).abs()));
    }
    (a..b).min_by(|&i, &j| (alt[i] - y).abs().total_cmp(&(alt[j] - y).abs()))
}

/// The track as lines to draw, in plot units: points less than a pixel (`px`) from the last one
/// kept are dropped. `None` breaks the line.
fn runs(pts: impl Iterator<Item = Option<([f64; 2], Color32)>>, px: [f64; 2]) -> Vec<Run> {
    let mut out: Vec<Run> = Vec::new();
    let mut last: Option<([f64; 2], Color32)> = None;
    let mut skipped: Option<[f64; 2]> = None;
    for p in pts {
        let Some((p, color)) = p else {
            if let (Some(p), Some(r)) = (skipped.take(), out.last_mut()) {
                r.pts.push(p.into());
            }
            last = None;
            continue;
        };
        let same = last.is_some_and(|(_, c)| c == color);
        if let (Some((q, _)), true) = (last, same) {
            if ((p[0] - q[0]) / px[0]).hypot((p[1] - q[1]) / px[1]) < 1.0 {
                skipped = Some(p);
                continue;
            }
        }
        skipped = None;
        if !same {
            if let (Some(r), true) = (out.last_mut(), last.is_some()) {
                r.pts.push(p.into()); // joined to the next run
            }
            out.push(Run { color, pts: Vec::new() });
        }
        out.last_mut().unwrap().pts.push(p.into());
        last = Some((p, color));
    }
    if let (Some(p), Some(r)) = (skipped, out.last_mut()) {
        r.pts.push(p.into());
    }
    out
}

/// The part of `n` samples, `x` giving each one's distance, that draws the distances `a` to `b`:
/// those in it and one more on each side, for the lines across its edges.
fn in_view(n: usize, x: impl Fn(usize) -> f64, (a, b): (f64, f64)) -> std::ops::Range<usize> {
    let first = |past: &dyn Fn(f64) -> bool| {
        let (mut lo, mut hi) = (0, n);
        while lo < hi {
            let mid = (lo + hi) / 2;
            if past(x(mid)) {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        lo
    };
    first(&|d| d >= a).saturating_sub(1)..(first(&|d| d > b) + 1).min(n)
}

/// The distance flown in the time range `t0` to `t1`, at least [`MIN_SPAN`] wide.
fn span_of(track: &Track, dist: &[f64], (t0, t1): (f64, f64)) -> (f64, f64) {
    let (first, last) = (track.t[0], track.t[track.t.len() - 1]);
    let at = |t: f64| value_at(&track.t, dist, t.clamp(first, last)).unwrap_or(0.0);
    let (a, b) = (at(t0), at(t1));
    let short = (MIN_SPAN - (b - a)).max(0.0) / 2.0;
    held_in((a - short, b + short), dist[dist.len() - 1])
}

/// The range `a` to `b` moved into the distance flown, keeping its width where it fits.
fn held_in((a, b): (f64, f64), total: f64) -> (f64, f64) {
    let by = if b - a >= total || a < 0.0 {
        -a
    } else if b > total {
        total - b
    } else {
        0.0
    };
    (a + by, b + by)
}

/// Whether zooming from the distances `shown` to `asked` is past the nearest it goes, so there
/// is nothing to ask the plots for.
fn nearer_than_shown(asked: (f64, f64), shown: (f64, f64)) -> bool {
    let width = asked.1 - asked.0;
    width < MIN_SPAN && width < shown.1 - shown.0
}

/// The time the distances `a` to `b` were flown in: from reaching `a` to leaving `b`, so what
/// was done on the spot at either is in it. The whole log for the whole distance.
fn times_of(track: &Track, dist: &[f64], log: (f64, f64), (a, b): (f64, f64)) -> (f64, f64) {
    let (n, total) = (dist.len(), dist[dist.len() - 1]);
    let (a, b) = held_in((a, b), total);
    if a <= 0.0 && b >= total {
        return log;
    }
    let between = |i: usize, d: f64| {
        let f = (d - dist[i - 1]) / (dist[i] - dist[i - 1]);
        track.t[i - 1] + (track.t[i] - track.t[i - 1]) * f
    };
    let i = dist.partition_point(|&d| d < a);
    let j = dist.partition_point(|&d| d <= b);
    let t0 = if i == 0 { track.t[0] } else { between(i, a) };
    let t1 = if j == n { track.t[n - 1] } else { between(j, b) };
    (t0, t1)
}

/// The profile, in a strip along the bottom of the pane. Asks for the terrain it needs.
pub fn ui(ui: &mut egui::Ui, st: &mut AppState, pf: &mut Profile, li: usize, under: Under<'_>) -> Pointed {
    let h = ui.available_height();
    egui::Panel::bottom((under.pane, "vertical-profile"))
        .resizable(true)
        .default_size(150.0)
        .size_range(90.0..=(h * 0.7).max(90.0))
        .show(ui, |ui| contents(ui, st, pf, li, under))
        .inner
}

fn contents(ui: &mut egui::Ui, st: &mut AppState, pf: &mut Profile, li: usize, under: Under<'_>) -> Pointed {
    let Under { pane, colors, fit, follow } = under;
    let id = st.logs[li].id;
    st.want_dem(id);
    let (units, dark) = (st.settings.units, ui.visuals().dark_mode);
    let l = &st.logs[li];
    let (track, log, log_key) = (l.track.clone(), l.log.clone(), l.key());
    // Only from the source chosen: after a switch, no ground until the new one has loaded.
    let elev = st.settings.terrain.elevation;
    let dem = l.dem_alt().filter(|d| d.0 == elev);
    if pf.shape.as_ref().is_none_or(|(k, _)| *k != (log_key, elev)) {
        let dist = distances(&track);
        let ground = dem.map_or(Vec::new(), |(_, t, v)| {
            t.iter().zip(v).filter_map(|(&t, &h)| Some([value_at(&track.t, &dist, t)?, h])).collect()
        });
        pf.shape = Some(((log_key, elev), Shape { dist, ground }));
    }
    let shape = &pf.shape.as_ref().unwrap().1;
    let total = shape.dist.last().copied().unwrap_or(0.0);
    let (per, dist_unit) = units.dist_axis(total);

    // The vehicle at the cursor.
    let t_now = st.shared.time().map(|t| st.to_log_time(t));
    let at = t_now.and_then(|t| {
        let t = t.clamp(track.t[0], *track.t.last()?);
        Some((value_at(&track.t, &shape.dist, t)?, track.at(t)?.2, dem.and_then(|(_, ts, v)| value_at(ts, v, t))))
    });

    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Vertical profile").strong());
        if let Some((d, alt, ground)) = at {
            ui.separator();
            let mut text = format!("{} · altitude {}", units.fmt_dist(d), units.fmt_alt(alt, 1));
            if let Some(g) = ground {
                text += &format!(" · ground {} · above ground {}", units.fmt_alt(g, 1), units.fmt_alt(alt - g, 1));
            }
            ui.label(text).on_hover_text(
                "At the cursor: the distance flown, and the heights there. Altitude is above sea \
                 level, as logged. It and the elevation data can disagree by several meters, so the height above ground may not be 0 on the ground.",
            );
        }
        if st.dem_busy {
            ui.spinner().on_hover_text("Loading terrain");
        } else if let Some((.., e)) = st.dem_error.as_ref().filter(|e| (e.0, e.1) == (id, elev)) {
            ui.colored_label(ui.visuals().warn_fg_color, "No terrain data")
                .on_hover_text(format!("The ground could not be loaded; it will be tried again shortly: {e}"));
        }
    });

    let to_plot = |d: f64, h: f64| [d / per, units.alt(h)];
    let view_of: ViewOf = (id, dist_unit, units.alt_unit());
    let last = pf.view.filter(|v| v.of == view_of);
    let auto = last.map_or(egui::Vec2b::TRUE, |v| v.auto);
    let size = last.map_or(egui::vec2(800.0, 120.0), |v| v.frame.size()).max(egui::Vec2::splat(1.0));

    // The distance shown: what was flown in the plots' time range, or the profile's own.
    let linked = st.settings.link_tool_time;
    let times = st.shared.zoom_to.or(st.shared.view_x).filter(|(a, b)| linked && b > a);
    let span = times.map(|(a, b)| span_of(&track, &shape.dist, (st.to_log_time(a), st.to_log_time(b))));
    let shown = match (span, last) {
        (Some(s), _) => s,
        (None, Some(v)) if !v.auto.x => (v.bounds.min()[0] * per, v.bounds.max()[0] * per),
        _ => (0.0, total.max(1.0)),
    };
    // Only what is in view is drawn, so the heights fit it.
    let track_shown = in_view(track.t.len(), |i| shape.dist[i], shown);
    let ground_shown = &shape.ground[in_view(shape.ground.len(), |i| shape.ground[i][0], shown)];
    let (lo, hi) = ground_shown
        .iter()
        .map(|g| g[1])
        .chain(track.alt[track_shown.clone()].iter().copied())
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| (a.min(v), b.max(v)));
    let corners = [to_plot(shown.0, lo), to_plot(shown.1, hi.max(lo + MIN_HEIGHT))];

    let kept = crate::time_filter::of_log(&st.shared.filter, &log);
    let height = last.filter(|v| !v.auto.y).map_or(corners[1][1] - corners[0][1], |v| v.bounds.height());
    let px = [(shown.1 - shown.0) / per / size.x as f64, height / size.y as f64].map(|v| v.max(1e-12));
    let key = DrawnKey {
        log: log_key,
        colors: colors.as_ref().map(|c| c.1.clone()),
        kept: kept.as_ref().map(|k| k.iter().map(|(a, b)| (a.to_bits(), b.to_bits())).collect()),
        units,
        dark,
        view: [shown.0, shown.1, px[0], px[1]].map(f64::to_bits),
    };
    if pf.drawn.as_ref().is_none_or(|(k, _)| *k != key) {
        let pts = track_shown.map(|i| {
            // Time filtered out is left out, as on the plots.
            if !crate::time_filter::shows(kept.as_deref(), track.t[i]) {
                return None;
            }
            // (the panes' mode colors suit any imagery; here they are on the theme's background)
            let color = match &colors {
                Some((c, _)) => c[i],
                None => log.mode_at(track.t[i]).map_or(Color32::GRAY, |m| mode_color(&m.name, dark)),
            };
            Some((to_plot(shape.dist[i], track.alt[i]), color))
        });
        pf.drawn = Some((key, runs(pts, px)));
    }
    let lines = &pf.drawn.as_ref().unwrap().1;

    let ground: Vec<PlotPoint> = ground_shown.iter().map(|g| to_plot(g[0], g[1]).into()).collect();
    let ground_color = ui.visuals().weak_text_color();
    let [r, g, b] = st.settings.vehicle_color;
    let (cursor_color, cursor_width) = crate::util::cursor_look(dark, st.playback.playing);
    let here = at.map(|(d, alt, _)| to_plot(d, alt));
    let plot = Plot::new((pane, "vertical-profile", view_of))
        .height(ui.available_height().max(40.0))
        // Heights go on fitting what is in view while it is dragged along, unless they were zoomed.
        .allow_drag([true, !auto.y])
        .x_axis_formatter(move |m, _| format!("{} {dist_unit}", logcore::fmt_num(m.value)))
        .y_axis_formatter(move |m, _| format!("{} {}", logcore::fmt_num(m.value), units.alt_unit()))
        .label_formatter(|_| None);
    let (resp, scroll) = show_spanned(plot, ui, span.map(|(a, b)| (a / per, b / per)), |pu| {
        if fit {
            pu.set_auto_bounds(egui::Vec2b::TRUE);
        }
        let auto = pu.auto_bounds();
        if let Some([x, _]) = here.filter(|_| follow && span.is_none() && !pu.response().dragged()) {
            // Zoomed in, and the vehicle has left the view: bring it back to the middle.
            let b = pu.plot_bounds();
            if (x < b.min()[0] || x > b.max()[0]) && !auto.x {
                pu.set_plot_bounds_x(x - b.width() / 2.0..=x + b.width() / 2.0);
            }
        }
        // Its bounds are the line's alone: the fill goes on down past any view.
        pu.line(
            Line::new("Ground", PlotPoints::Owned(ground))
                .stroke(Stroke::new(1.5, ground_color))
                .fill(-1e5)
                .fill_alpha(0.4)
                .allow_hover(false),
        );
        for r in lines {
            pu.line(
                Line::new("Altitude", PlotPoints::Borrowed(&r.pts))
                    .stroke(Stroke::new(2.0, r.color))
                    .allow_hover(false),
            );
        }
        // The range to fit, however the lines were thinned.
        pu.points(Points::new("", corners.to_vec()).radius(0.0).color(Color32::TRANSPARENT).allow_hover(false));
        if let Some([x, y]) = here.filter(|h| (shown.0..=shown.1).contains(&(h[0] * per))) {
            pu.vline(VLine::new("Cursor", x).stroke(Stroke::new(cursor_width, cursor_color)).allow_hover(false));
            pu.points(Points::new("Vehicle", [x, y]).radius(4.0).color(Color32::from_rgb(r, g, b)).allow_hover(false));
        }
        auto
    });
    let (frame, bounds) = (*resp.transform.frame(), *resp.transform.bounds());
    let view = View { of: view_of, bounds, frame, auto: resp.inner };
    if pf.view != Some(view) {
        // Drawn again for the new view.
        ui.ctx().request_repaint();
    }
    pf.view = Some(view);

    // The plots go where the user moved the profile (as in `TimeLink::show`).
    let r = &resp.response;
    let boxed = box_zoomed(ui.ctx(), r.id);
    if linked {
        let dragged = r.dragged_by(egui::PointerButton::Primary) && r.drag_delta().x != 0.0;
        let (a, b) = (bounds.min()[0] * per, bounds.max()[0] * per);
        // (only a zoom: panned at the least distance, rounding can make it a hair shorter)
        let too_near = (boxed || scroll == Scroll::Zoom) && nearer_than_shown((a, b), shown);
        if r.double_clicked() {
            st.shared.fit_asked = true;
        } else if (dragged || boxed || scroll != Scroll::None) && !too_near {
            if dragged || boxed || scroll == Scroll::Pan {
                st.shared.following = false;
            }
            let (t0, t1) = times_of(&track, &shape.dist, (log.t_min, log.t_max), (a, b));
            if t1 > t0 {
                st.shared.zoom(Some((st.to_timeline(t0), st.to_timeline(t1))));
                ui.ctx().request_repaint();
            }
        }
    }

    let hovered = r.hover_pos().filter(|p| frame.contains(*p)).and_then(|p| {
        let v = resp.transform.value_from_position(p);
        let reach = resp.transform.dvalue_dpos()[0].abs() * REACH as f64 * per;
        let y = v.y / units.alt(1.0);
        nearest(&shape.dist, &track.alt, v.x * per, y, reach).map(|i| track.t[i])
    });
    let mut clicked = hovered.filter(|_| r.clicked());
    if let (Some(t), true) = (clicked, span.is_some()) {
        // In view on the plots already: they stay where they are.
        st.shared.cursor_t = Some(st.to_timeline(t));
        clicked = None;
    }
    r.context_menu(|ui| {
        let tip = "Against time, on the active plot: DEM.Alt, with TERR.TerrH if the log has it";
        if ui.button("Plot altitude and terrain").on_hover_text(tip).clicked() {
            st.plot_terrain(id, true);
            ui.close();
        }
        if ui.button("Plot terrain only").on_hover_text(tip).clicked() {
            st.plot_terrain(id, false);
            ui.close();
        }
        ui.separator();
        ui.checkbox(&mut st.settings.link_tool_time, "Link time")
            .on_hover_text("Zoom and pan this profile, the analysis plots and the log plots together");
    });
    Pointed { hovered, clicked }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Made-up places: 100 m north, a stop, then a reset 1° away.
    #[test]
    fn distance_is_over_the_ground_without_jumps() {
        let d = 100.0 / 111_320.0;
        let track = Track {
            t: vec![0.0, 1.0, 2.0, 3.0],
            lat: vec![10.0, 10.0 + d, 10.0 + d, 11.0],
            lon: vec![20.0; 4],
            alt: vec![0.0; 4],
            ..Default::default()
        };
        let got = distances(&track);
        for (g, w) in got.iter().zip([0.0, 100.0, 100.0, 100.0]) {
            assert!((g - w).abs() < 1e-6, "{got:?}");
        }
    }

    #[test]
    fn a_climb_on_the_spot_is_told_apart_by_altitude() {
        let (dist, alt) = ([0.0, 50.0, 50.0, 50.0, 400.0], [0.0, 0.0, 30.0, 60.0, 60.0]);
        assert_eq!(nearest(&dist, &alt, 51.0, 33.0, 5.0), Some(2));
        assert_eq!(nearest(&dist, &alt, 51.0, 90.0, 5.0), Some(3));
        assert_eq!(nearest(&dist, &alt, 300.0, 0.0, 5.0), Some(4), "none in reach: the nearer");
        assert_eq!(nearest(&dist, &alt, 900.0, 0.0, 5.0), Some(4));
        assert_eq!(nearest(&[], &[], 1.0, 1.0, 5.0), None);
    }

    #[test]
    fn values_between_samples() {
        let (t, v) = ([1.0, 3.0], [10.0, 20.0]);
        assert_eq!(
            [0.5, 1.0, 2.0, 3.0, 3.5].map(|x| value_at(&t, &v, x)),
            [None, Some(10.0), Some(15.0), Some(20.0), None]
        );
    }

    /// Runs meet where the color changes but not across a gap, and points closer than a pixel
    /// are dropped, but not the last before either.
    #[test]
    fn the_track_is_thinned_into_runs() {
        let (a, b) = (Color32::RED, Color32::BLUE);
        let p = |x: f64, c| Some(([x, 0.0], c));
        let pts = [p(0.0, a), p(0.1, a), p(2.0, a), p(3.0, b), p(5.0, b), p(5.1, b), None, p(9.0, b), p(9.1, b)];
        let r = runs(pts.into_iter(), [1.0; 2]);
        let xs: Vec<Vec<f64>> = r.iter().map(|r| r.pts.iter().map(|p| p.x).collect()).collect();
        assert_eq!(xs, [vec![0.0, 2.0, 3.0], vec![3.0, 5.0, 5.1], vec![9.0, 9.1]]);
    }

    /// 100 m, 10 s on the spot, and 100 m more.
    fn stop_and_go() -> (Track, Vec<f64>) {
        let track = Track { t: vec![10.0, 20.0, 30.0, 40.0], alt: vec![0.0; 4], ..Default::default() };
        (track, vec![0.0, 100.0, 100.0, 200.0])
    }

    #[test]
    fn a_time_range_and_its_distance() {
        let (track, d) = stop_and_go();
        let log = (0.0, 50.0);
        let there_and_back = |t| times_of(&track, &d, log, span_of(&track, &d, t));
        assert_eq!(span_of(&track, &d, (15.0, 35.0)), (50.0, 150.0));
        assert_eq!(there_and_back((15.0, 35.0)), (15.0, 35.0), "no drift");
        assert_eq!(span_of(&track, &d, log), (0.0, 200.0));
        assert_eq!(there_and_back(log), log, "all of it is the whole log");
        // On the spot: some distance around it all the same, held to what was flown.
        assert_eq!(span_of(&track, &d, (22.0, 25.0)), (90.0, 110.0));
        assert_eq!(span_of(&track, &d, (0.0, 5.0)), (0.0, 20.0));
        // A stop at the edge of the range is in it.
        assert_eq!(times_of(&track, &d, log, (100.0, 150.0)), (20.0, 35.0));
        assert_eq!(times_of(&track, &d, log, (50.0, 100.0)), (15.0, 30.0));
        // Panned past an end: as wide, up to it.
        assert_eq!(times_of(&track, &d, log, (-50.0, 50.0)), (10.0, 30.0));
        assert_eq!(times_of(&track, &d, log, (150.0, 250.0)), (20.0, 40.0));
        assert_eq!(times_of(&track, &d, log, (-50.0, 250.0)), log, "zoomed out past both");
    }

    #[test]
    fn what_is_in_view_has_a_neighbor_each_side() {
        let d = [0.0, 10.0, 20.0, 30.0, 40.0];
        assert_eq!(in_view(5, |i| d[i], (15.0, 25.0)), 1..4);
        assert_eq!(in_view(5, |i| d[i], (0.0, 40.0)), 0..5);
        assert_eq!(in_view(0, |_| 0.0, (0.0, 40.0)), 0..0);
    }
}
