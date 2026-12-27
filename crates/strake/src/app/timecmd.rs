//! Typed commands that place the cursor or the A/B ruler at exact times, or zoom to a range:
//! `cursor 754.2` (or `goto`), `goto 205 265` (zooms the plots to that range),
//! `measure 120 +500ms`, `measure +500ms` (from the cursor). Times are read as the plots'
//! clock shows them (see [`crate::clock::Clock::parse_time`]); `boot:`, `start:`, `utc:` or
//! `local:` before a time reads it on that clock instead.

use super::palette::{Cmd, Entry};
use super::*;
use crate::clock::ClockMode;

/// The commands: name, arguments, what they do.
pub(crate) const COMMANDS: [(&str, &str, &str); 3] = [
    ("cursor", "TIME", "Place the cursor at a time"),
    ("goto", "T0 [T1]", "Place the cursor at a time, or zoom the plots to a range"),
    ("measure", "[T0] T1", "Measure between two times, or from the cursor"),
];

/// A command's arguments as times: whitespace-separated, a clock prefix written apart
/// (`utc: 14:00`) joined to the time after it, and a unit (`1500 us`) to the number before.
fn times(rest: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in rest.split_whitespace() {
        match out.last_mut() {
            Some(prev) if prev.ends_with(':') && ClockMode::split_prefix(prev).0.is_some() && prev.len() <= 6 => {
                prev.push_str(w)
            }
            Some(prev) if prev.ends_with(|c: char| c.is_ascii_digit()) && crate::clock::unit(w).is_some() => {
                prev.push_str(w)
            }
            _ => out.push(w.to_string()),
        }
    }
    out
}

impl App {
    /// A typed time on the timeline: on the plots' clock, or the one its prefix names.
    fn read_time(&self, text: &str, base: Option<f64>) -> Result<f64, String> {
        let (mode, t) = ClockMode::split_prefix(text);
        let clock = match mode {
            Some(m) => {
                let c = self.st.clock_for(m);
                if matches!(m, ClockMode::Utc | ClockMode::Local) && !c.is_wall() {
                    return Err("this log has no GPS time, so no wall-clock times".into());
                }
                c
            }
            None => self.st.clock(),
        };
        // A wall-clock time without a date is taken on the day nearest the base (measure's
        // first time, for its second: so 23:59 00:01 spans midnight), else the cursor.
        // (what the plots show only when that is of the logs: empty plots show 0 to 1)
        let shown = self.st.shared.view_x.map(|(a, b)| (a + b) / 2.0);
        let shown = shown.filter(|t| self.st.time_span().is_some_and(|(a, b)| (a..=b).contains(t)));
        let near = base.or(self.st.shared.cursor_t).or(shown);
        let near = near.or_else(|| self.st.current_log().map(|l| l.log.t_min + l.offset())).unwrap_or(0.0);
        clock.parse_time(t, near, base)
    }

    /// The palette's line for a typed `cursor`, `goto` or `measure`: where it puts the
    /// cursor, ruler or view, or why it can't. None when the text doesn't start with one.
    pub(super) fn typed_time(&self, query: &str) -> Option<Entry> {
        let q = query.trim();
        let (name, rest) = q.split_once(char::is_whitespace).unwrap_or((q, ""));
        let name = name.to_ascii_lowercase();
        let (_, args, what) = COMMANDS.iter().find(|(n, _, _)| *n == name)?;
        // The line says what is wrong; its hover, what the command does.
        let usage = format!("{name} {args}: {what}");
        let no = |label: String| Some(Entry::new("View", label, Cmd::Nothing).needs(false, usage.clone()));
        if self.st.current_log().is_none() {
            return no(format!("{name}: open a log first"));
        }
        let ts = times(rest);
        let clock = self.st.clock();
        let show = |t: f64| clock.fmt(t);
        let cursor = self.st.shared.cursor_t;
        match (name.as_str(), ts.as_slice()) {
            ("cursor" | "goto", [t]) => match self.read_time(t, cursor) {
                Ok(t) => Some(Entry::new("View", format!("Cursor at {}", show(t)), Cmd::Cursor(t))),
                Err(e) => no(format!("{name}: {e}")),
            },
            ("goto", [a, b]) => {
                let a = match self.read_time(a, cursor) {
                    Ok(a) => a,
                    Err(e) => return no(format!("goto: start: {e}")),
                };
                match self.read_time(b, Some(a)) {
                    Ok(b) if b == a => no("goto: the start and end are the same time".into()),
                    Ok(b) => {
                        let (a, b) = (a.min(b), a.max(b));
                        let label = format!("Zoom from {} to {} ({})", show(a), show(b), crate::util::fmt_time(b - a));
                        Some(Entry::new("View", label, Cmd::Range(a, b)))
                    }
                    Err(e) => no(format!("goto: end: {e}")),
                }
            }
            ("measure", [_] | [_, _]) => {
                // One time: from the cursor to it.
                let (a, b) = match ts.as_slice() {
                    [b] => match cursor {
                        Some(a) => (Ok(a), b),
                        None => return no("measure: one time measures from the cursor: place it first".into()),
                    },
                    [a, b] => (self.read_time(a, cursor), b),
                    _ => unreachable!("one or two times"),
                };
                let a = match a {
                    Ok(a) => a,
                    Err(e) => return no(format!("measure: A: {e}")),
                };
                match self.read_time(b, Some(a)) {
                    Ok(b) if b == a => no("measure: A and B are the same time".into()),
                    Ok(b) => Some(Entry::new(
                        "View",
                        format!(
                            "Measure from A {} to B {} ({})",
                            show(a),
                            show(b),
                            crate::util::fmt_time((b - a).abs())
                        ),
                        Cmd::Measure(a, b),
                    )),
                    Err(e) => no(format!("measure: B: {e}")),
                }
            }
            _ => no(format!("{name} {args}: {}", hint(&name))),
        }
    }

    /// Put the cursor at `t`, moving the plots to it if it is out of view. A live log
    /// stops being followed, which would move the cursor and plots on at once.
    pub(super) fn place_cursor(&mut self, t: f64) {
        self.st.shared.following = false;
        let in_view = self.st.shared.view_x.is_some_and(|(a, b)| (a..=b).contains(&t));
        if in_view {
            self.st.shared.cursor_t = Some(t);
        } else {
            self.st.shared.center_on(t);
        }
    }

    /// Zoom the plots to exactly the range between `a` and `b`. The cursor moves to its start unless
    /// it is already in the range; the ruler stays as it is. A live log stops being followed.
    pub(super) fn goto_range(&mut self, a: f64, b: f64) {
        let (a, b) = (a.min(b), a.max(b));
        self.st.shared.following = false;
        if !self.st.shared.cursor_t.is_some_and(|t| (a..=b).contains(&t)) {
            self.st.shared.cursor_t = Some(a);
        }
        self.st.shared.zoom(Some((a, b)));
    }

    /// Set the A/B ruler to `a` and `b`, and show the span between them with a margin (a
    /// live log no longer followed).
    pub(super) fn measure(&mut self, a: f64, b: f64) {
        self.st.shared.following = false;
        self.st.shared.ruler = Some((a, Some(b)));
        let (lo, hi) = (a.min(b), a.max(b));
        let pad = (hi - lo) * 0.1;
        let view = (lo - pad, hi + pad);
        if view.0.is_finite() && view.1.is_finite() {
            self.st.shared.zoom(Some(view));
        }
    }
}

/// How to type a command's times, for a line with the wrong number of them.
fn hint(name: &str) -> &'static str {
    match name {
        "goto" => "a time (754.2), or two to zoom the plots to that range (205 265, 205 +60s)",
        "cursor" => "a time as the plots' clock shows it (754.2, 12:34.5, 14:32:10 on a wall clock), or +/- from the cursor (+1.5s)",
        _ => "two times, a time and +WIDTH (measure 120 +500ms), or one time to measure from the cursor (measure +500ms)",
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn prefixes_join_the_time_after_them() {
        assert_eq!(super::times("utc: 14:00 +2s"), ["utc:14:00", "+2s"]);
        assert_eq!(super::times(" 12  13 "), ["12", "13"]);
        assert_eq!(super::times("12:34:"), ["12:34:"], "not a prefix");
    }

    #[test]
    fn units_join_the_number_before_them() {
        assert_eq!(super::times("1500 us"), ["1500us"]);
        assert_eq!(super::times("120 +500 ms"), ["120", "+500ms"]);
        assert_eq!(super::times("2 min 150 s"), ["2min", "150s"]);
        assert_eq!(super::times("12 soon"), ["12", "soon"], "not a unit");
    }
}
