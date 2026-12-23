//! A plot's series as CSV, and the plot as a PNG image.

use crate::state::{AppState, Bg, CachedSeries};
use std::fmt::Write;
use std::path::PathBuf;
use std::sync::Arc;

/// Series as CSV: a `time` column, then one column per series (headed by its name and
/// unit), one row per distinct sample time in `range` (all of them without one). Series
/// sampled at other times leave their cell empty, rather than repeating or interpolating
/// a value they never had.
/// Only each series' samples in its `kept` stretches are written (a mode filter's, per
/// series as each may come from another log; missing or `None`: all of them).
pub fn csv(
    series: &[(String, Arc<CachedSeries>)],
    range: Option<(f64, f64)>,
    kept: &[Option<Vec<(f64, f64)>>],
) -> String {
    let (t0, t1) = range.unwrap_or((f64::NEG_INFINITY, f64::INFINITY));
    let spans: Vec<(usize, usize)> = series
        .iter()
        // In total order, as the series are sorted (a NaN time must not stop the search early).
        .map(|(_, s)| {
            (
                s.time.partition_point(|&t| t.total_cmp(&t0).is_lt()),
                s.time.partition_point(|&t| logcore::at_or_before(t, t1)),
            )
        })
        .collect();
    let mut out = String::from("time");
    for (name, s) in series {
        let head = match &s.unit {
            Some(u) if !u.is_empty() => format!("{name} [{u}]"),
            _ => name.clone(),
        };
        out.push(',');
        out.push_str(&quote(&head));
    }
    out.push('\n');
    // Merge the series' sample times in order.
    let mut at: Vec<usize> = spans.iter().map(|s| s.0).collect();
    loop {
        // A sample without a valid time can't be placed in a row: skip it (comparing a
        // NaN time to the row's would never match, and the merge would not advance). So is
        // one the mode filter hides.
        for (k, (_, s)) in series.iter().enumerate() {
            let kept = kept.get(k).and_then(|k| k.as_deref());
            while at[k] < spans[k].1 && (!s.time[at[k]].is_finite() || !crate::mode_filter::shows(kept, s.time[at[k]]))
            {
                at[k] += 1;
            }
        }
        let next = series
            .iter()
            .zip(&at)
            .zip(&spans)
            .filter(|((_, &i), &(_, end))| i < end)
            .map(|(((_, s), &i), _)| s.time[i])
            .min_by(f64::total_cmp);
        let Some(t) = next else { break };
        let _ = write!(out, "{t}");
        for (k, (_, s)) in series.iter().enumerate() {
            out.push(',');
            if at[k] < spans[k].1 && s.time[at[k]] == t {
                let v = s.values[at[k]];
                if v.is_finite() {
                    let _ = write!(out, "{v}");
                }
                at[k] += 1;
            }
        }
        out.push('\n');
    }
    out
}

/// A CSV field, quoted when it holds a comma, quote or line break.
fn quote(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// Ask where to save a `name.ext` file; the extension is added if the user left it off.
pub fn save_dialog(name: &str, what: &str, ext: &str) -> Option<PathBuf> {
    crate::dialogs::dialog(crate::dialogs::Dir::Save)
        .set_file_name(format!("{name}.{ext}"))
        .add_filter(what, &[ext])
        .save_file()
        .inspect(|p| crate::dialogs::used(crate::dialogs::Dir::Save, p))
        .map(|mut p| {
            if p.extension().is_none() {
                p.set_extension(ext);
            }
            p
        })
}

/// The part of the next rendered frame inside `rect` (in points): saved as a PNG at `path`,
/// and copied to the clipboard if `copy`. The result shows in the notice bar like other
/// exports.
pub fn capture(st: &mut AppState, rect: egui::Rect, path: Option<PathBuf>, copy: bool) {
    if path.is_none() && !copy {
        return;
    }
    st.jobs += 1;
    let (tx, ctx) = (st.tx.clone(), st.ctx.clone());
    let ppp = ctx.pixels_per_point();
    st.ctx.request_screenshot(move |img| {
        let part = img.region(&rect, Some(ppp));
        let Some(path) = path else {
            // Only copied: nothing to encode, so no thread.
            ctx.copy_image(part);
            let _ = tx.send(Bg::Job(Ok("Copied the plot to the clipboard".to_string())));
            ctx.request_repaint();
            return;
        };
        if copy {
            ctx.copy_image(part.clone());
        }
        // Encoding a large image takes a moment: off the UI thread.
        std::thread::spawn(move || {
            let r = crate::util::guarded("Saving the image", || {
                let [w, h] = part.resolution();
                let rgba: Vec<u8> = part.pixels().iter().flat_map(|p| p.to_srgba_unmultiplied()).collect();
                let also = if copy { " (and copied it to the clipboard)" } else { "" };
                match image::RgbaImage::from_raw(w as u32, h as u32, rgba) {
                    Some(im) => {
                        im.save(&path).map(|_| format!("Wrote {}{also}", path.display())).map_err(|e| e.to_string())
                    }
                    None => Err("the image has no size".to_string()),
                }
            });
            let _ = tx.send(Bg::Job(r));
            ctx.request_repaint();
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn series(time: &[f64], values: &[f64], unit: Option<&str>) -> Arc<CachedSeries> {
        Arc::new(CachedSeries {
            time: time.to_vec(),
            values: values.to_vec(),
            min: 0.0,
            max: 0.0,
            unit: unit.map(str::to_string),
            stats: crate::util::RangeStats::new(values),
        })
    }

    #[test]
    fn invalid_times_are_skipped_and_empty_series_are_fine() {
        let a = series(&[0.0, f64::NAN, 1.0, f64::INFINITY], &[1.0, 2.0, 3.0, 4.0], None);
        let b = series(&[], &[], None);
        let s = vec![("a".to_string(), a), ("b".to_string(), b)];
        assert_eq!(csv(&s, None, &[]), "time,a,b\n0,1,\n1,3,\n");
        assert_eq!(csv(&[], None, &[]), "time\n");
    }

    #[test]
    fn merges_sample_times_and_leaves_gaps_empty() {
        let a = series(&[0.0, 1.0, 2.0, 3.0], &[10.0, 11.0, f64::NAN, 13.0], Some("m"));
        let b = series(&[0.5, 1.0, 2.5], &[1.0, 2.0, 3.0], None);
        let s = vec![("ATT.Roll".to_string(), a), ("x, y".to_string(), b)];
        assert_eq!(csv(&s, None, &[]), "time,ATT.Roll [m],\"x, y\"\n0,10,\n0.5,,1\n1,11,2\n2,,\n2.5,,3\n3,13,\n");
        assert_eq!(csv(&s, Some((0.9, 2.0)), &[]), "time,ATT.Roll [m],\"x, y\"\n1,11,2\n2,,\n");
        // A mode filter keeping 0..1 for the first series and 2..3 for the second.
        let kept = [Some(vec![(0.0, 1.0)]), Some(vec![(2.0, 3.0)])];
        assert_eq!(csv(&s, None, &kept), "time,ATT.Roll [m],\"x, y\"\n0,10,\n1,11,\n2.5,,3\n");
    }
}
