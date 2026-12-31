//! One message's rows as a table: every field, raw values, filtered by a condition and
//! synced to the cursor. Click a row to move the cursor there.

use crate::state::{AppState, LogKey};
use egui::RichText;
use egui_extras::{Column, TableBuilder};
use logcore::{Log, MsgTable};

#[derive(Default)]
pub struct RowsState {
    /// The message shown, by table name (`GPS`, `GPS[1]`); kept across logs.
    pub msg: String,
    /// Optional single field of `msg` to display (all fields when `None`).
    pub field: Option<String>,
    /// A condition rows must meet, e.g. `Status < 3`.
    pub cond: String,
    /// Only rows in the plots' time range.
    pub in_range: bool,
    /// Text typed in the message picker.
    search: String,
    /// What `pass` was worked out for: the log's data, the message and the condition.
    key: Option<(LogKey, String, String)>,
    /// Rows meeting the condition (all rows without one), in time order.
    pass: Vec<usize>,
    /// Why the condition could not be used.
    err: Option<String>,
    /// The cursor (timeline time) the table last scrolled to, as in the Messages pane.
    followed: Option<f64>,
    /// Holds a condition being typed until it stops changing, on a large table.
    settle: crate::util::Settle<String>,
    /// The condition last typed to a pause: only then are the fields it names read.
    settled: Option<String>,
    /// The message's fields were still being read last frame, so no rows are shown.
    reading: bool,
}

/// Rows above which a condition is worked out only once typing pauses (every keystroke
/// would otherwise evaluate it over the whole table: a raw IMU table has millions), and
/// fields are read from the log on a worker.
const SETTLE_ROWS: usize = 50_000;

/// Rows of `t` that meet `cond` (every row for an empty one). Bare field names belong to
/// `t` (`Status < 3`); other messages' fields are taken at their last value at or before
/// each row, as in plot expressions.
pub(crate) fn select(log: &Log, t: &MsgTable, cond: &str) -> Result<Vec<usize>, String> {
    if cond.trim().is_empty() {
        return Ok((0..t.len()).collect());
    }
    let e = expr::parse_in(cond, &t.name).map_err(|e| e.to_string())?;
    if e.fields().is_empty() {
        return Err("the condition names no field".into());
    }
    // On this message's own rows whichever field comes first: evaluating on another's
    // times and resampling would judge each row by this message's previous value.
    let v = expr::eval_on(log, &e, &t.time).map_err(|e| e.to_string())?;
    Ok(v.iter().enumerate().filter(|(_, &x)| x != 0.0 && !x.is_nan()).map(|(i, _)| i).collect())
}

/// The columns `cond` reads, for rows of `t`: none if it can't be parsed.
fn cond_columns<'a>(log: &'a Log, t: &MsgTable, cond: &str) -> Vec<&'a logcore::Column> {
    let Ok(e) = expr::parse_in(cond, &t.name) else { return Vec::new() };
    e.fields().iter().filter_map(|(m, f)| Some(log.field_column(&format!("{m}.{f}"))?.1)).collect()
}

/// The part of `pass` (row indices of `t`, in time order) between `t0` and `t1` (log time).
fn in_span(t: &MsgTable, pass: &[usize], (t0, t1): (f64, f64)) -> (usize, usize) {
    let a = pass.partition_point(|&i| t.time[i].total_cmp(&t0).is_lt());
    let b = pass.partition_point(|&i| logcore::at_or_before(t.time[i], t1));
    (a, b.max(a))
}

/// The message picker: every message of the log, narrowed by what is typed.
fn picker(ui: &mut egui::Ui, rs: &mut RowsState, log: &Log) {
    let text = if rs.msg.is_empty() { "Message…".to_string() } else { rs.msg.clone() };
    egui::ComboBox::from_id_salt("rows-msg")
        .selected_text(text)
        .height(400.0)
        .show_ui(ui, |ui| {
            let r = ui.add(egui::TextEdit::singleline(&mut rs.search).hint_text("Filter").desired_width(160.0));
            if !r.has_focus() && rs.search.is_empty() {
                r.request_focus();
            }
            let fuzzy = crate::util::Fuzzy::new(rs.search.trim());
            for name in log.messages.keys().filter(|n| fuzzy.is_empty() || fuzzy.matches(n)) {
                if ui.selectable_label(*name == rs.msg, name).clicked() {
                    if rs.msg != *name {
                        rs.msg = name.clone();
                        rs.field = None;
                    }
                    rs.search.clear();
                }
            }
        })
        .response
        .on_hover_text("The message whose rows are listed");
}

pub fn ui(ui: &mut egui::Ui, st: &mut AppState) {
    let Some(l) = st.current_log() else {
        crate::util::empty_pane(ui, crate::util::NO_LOG);
        return;
    };
    let (log, data_key, offset, live) = (l.log.clone(), l.data_key(), l.offset(), l.is_live());
    let mut rs = std::mem::take(&mut st.rows);
    let mut export = false;
    ui.horizontal(|ui| {
        picker(ui, &mut rs, &log);
        if let Some(t) = log.table(&rs.msg) {
            let sel = rs.field.as_deref().unwrap_or("All fields");
            egui::ComboBox::from_id_salt("rows-field").selected_text(sel).show_ui(ui, |ui| {
                ui.selectable_value(&mut rs.field, None, "All fields");
                for f in &t.fields {
                    ui.selectable_value(&mut rs.field, Some(f.name.clone()), &f.name);
                }
            });
        }
        let r = ui.add(
            egui::TextEdit::singleline(&mut rs.cond)
                .hint_text("Condition, e.g. Status < 3")
                .desired_width(220.0)
                .font(egui::TextStyle::Monospace),
        );
        r.on_hover_text(
            "Rows where this is true. Fields of this message by name (Status), others as MSG.Field \
             (their value at each row's time); the plot expression language: < <= == != && || ! and functions",
        );
        ui.checkbox(&mut rs.in_range, "Plot range only").on_hover_text(
            "Only rows in the time range the plots show, and in the time their filter keeps (flight modes, condition)",
        );
        export = ui
            .add_enabled(!rs.reading, egui::Button::new("Export CSV…"))
            .on_hover_text("The rows shown, every field")
            .clicked();
    });
    let Some(t) = log.table(&rs.msg) else {
        ui.add_space(8.0);
        ui.label(if rs.msg.is_empty() {
            "Pick a message to list its rows. A message in the Fields pane also has \"Show rows\" (right-click)."
                .to_string()
        } else {
            format!("No {} in this log.", rs.msg)
        });
        st.rows = rs;
        return;
    };
    let key = (data_key, rs.msg.clone(), rs.cond.clone());
    // A new log or message is shown at once; a condition being typed on a large table
    // waits for a pause (the last good rows stay up meanwhile).
    let new_table = rs.key.as_ref().is_none_or(|k| k.0 != key.0 || k.1 != key.1);
    let immediate = new_table || t.len() < SETTLE_ROWS || rs.cond.trim().is_empty();
    // Large columns are read on a worker first, as the plots do. Not a live log's: each
    // update has new ones, and the rows would come and go.
    let ctx = ui.ctx().clone();
    let ready = |columns: Vec<&logcore::Column>| {
        live || crate::state::columns_ready(columns.into_iter().filter(|c| c.len() >= SETTLE_ROWS), &ctx)
    };
    let changed = rs.key.as_ref() != Some(&key);
    let settled = changed && (rs.settled.as_ref() == Some(&rs.cond) || rs.settle.ready(&rs.cond, immediate, ui.ctx()));
    if settled {
        rs.settled = Some(rs.cond.clone());
    }
    let reading_cond = settled && !ready(cond_columns(&log, t, &rs.cond));
    let rebuilt = settled && !reading_cond;
    let fields: Vec<usize> =
        match rs.field.as_deref().and_then(|name| t.field_index(name)).filter(|&i| i < t.columns.len()) {
            Some(i) => vec![i],
            None => (0..t.fields.len().min(t.columns.len())).collect(),
        };
    let reading_shown = !ready(fields.iter().map(|&i| &t.columns[i]).collect());
    // Nothing to show yet, or (when only the condition is being read) the rows of the last one.
    rs.reading = reading_shown || (reading_cond && new_table);
    if rs.reading {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(format!("Reading {}…", rs.msg));
        });
        st.rows = rs;
        return;
    }
    // The same rows of a live log, and newer ones: no reason to scroll.
    let grew = live && rs.key.as_ref().is_some_and(|(k, msg, cond)| k.0 == key.0 .0 && *msg == key.1 && *cond == key.2);
    if rebuilt {
        match select(&log, t, &rs.cond) {
            Ok(p) => {
                rs.pass = p;
                rs.err = None;
            }
            Err(e) => {
                // Keep the rows of the last good condition while one is being typed.
                if rs.key.as_ref().is_none_or(|k| k.0 != key.0 || k.1 != key.1) {
                    rs.pass = (0..t.len()).collect();
                }
                rs.err = Some(e);
            }
        }
        rs.key = Some(key);
    }
    let span = match st.shared.view_x.filter(|_| rs.in_range) {
        Some((a, b)) => in_span(t, &rs.pass, (a - offset, b - offset)),
        None => (0, rs.pass.len()),
    };
    // With the plots' range, a filter keeps only the rows in the time it keeps.
    let kept = if rs.in_range { crate::time_filter::current_spans(st) } else { None };
    let filtered: Vec<usize>;
    let shown: &[usize] = match kept.as_deref() {
        Some(k) => {
            filtered = rs.pass[span.0..span.1]
                .iter()
                .copied()
                .filter(|&i| crate::time_filter::shows(Some(k), t.time[i]))
                .collect();
            &filtered
        }
        None => &rs.pass[span.0..span.1],
    };
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("{} of {} rows", shown.len(), t.len())).small().weak());
        if reading_cond {
            ui.spinner();
            ui.label(RichText::new("Reading the condition's fields…").small().weak());
        }
        if !rs.cond.trim().is_empty()
            && rs.err.is_none()
            && !shown.is_empty()
            && ui
                .small_button("Zoom to match")
                .on_hover_text("Zoom the plots to the first..last matching row (ready for File → Export slice)")
                .clicked()
        {
            st.shared.zoom(Some((t.time[shown[0]] + offset, t.time[*shown.last().unwrap()] + offset)));
        }
        if let Some(e) = &rs.err {
            ui.label(RichText::new(format!("Condition: {e}")).small().color(ui.visuals().error_fg_color));
        }
    });
    if export {
        if let Some(out) = crate::plot_export::save_dialog(&csv_name(st, &rs.msg), "CSV", "csv") {
            let (log, msg, field, rows) = (log.clone(), rs.msg.clone(), rs.field.clone(), shown.to_vec());
            st.spawn_job(move || write_csv(&log, &msg, field.as_deref(), &rows, offset, &out));
        }
    }

    // In this log's own time.
    let cursor = st.shared.cursor_t.map(|c| c - offset).filter(|c| !c.is_nan());
    let near = cursor
        .filter(|_| !shown.is_empty())
        .map(|c| shown.partition_point(|&i| logcore::at_or_before(t.time[i], c)).saturating_sub(1));
    let enums: Vec<_> = fields.iter().map(|&i| st.log_enums.field(&log, &t.name, &t.fields[i].name)).collect();
    let mut jump = None;
    let clock = st.clock();
    egui::ScrollArea::horizontal().auto_shrink([false, false]).show(ui, |ui| {
        let mut table = TableBuilder::new(ui).id_salt(("rows", &t.name, rs.field.as_deref().unwrap_or("")));
        if st.shared.cursor_t != rs.followed || (rebuilt && !grew) {
            rs.followed = st.shared.cursor_t;
            if let Some(i) = near {
                table = table.scroll_to_row(i, Some(egui::Align::Center));
            }
        }
        table
            // As wide as the pane, so the wheel works beside a narrow table too.
            .auto_shrink([false, true])
            .striped(true)
            .sense(egui::Sense::click())
            .column(Column::exact(if clock.is_wall() { 105.0 } else { 90.0 }))
            .columns(Column::auto().at_least(40.0).resizable(true).clip(true), fields.len())
            .header(18.0, |mut h| {
                h.col(|ui| {
                    ui.strong("Time");
                });
                for &i in &fields {
                    let f = &t.fields[i];
                    h.col(|ui| {
                        let r = ui.strong(&f.name);
                        if let Some(u) = &f.unit {
                            r.on_hover_text(u);
                        }
                    });
                }
            })
            .body(|body| {
                body.rows(18.0, shown.len(), |mut row| {
                    let k = row.index();
                    let r = shown[k];
                    row.set_selected(Some(k) == near);
                    row.col(|ui| {
                        let tt = t.time[r];
                        ui.label(RichText::new(clock.fmt(tt + offset)).monospace())
                            .on_hover_text(format!("{}\n{tt:.6} s since boot", clock.fmt_full(tt + offset)));
                    });
                    for (j, &i) in fields.iter().enumerate() {
                        row.col(|ui| {
                            let resp =
                                ui.add(egui::Label::new(RichText::new(t.columns[i].display(r)).monospace()).truncate());
                            if let (Some(e), Some(v)) = (&enums[j], t.columns[i].num_at(r).as_ref()) {
                                resp.on_hover_text(e.describe(*v));
                            }
                        });
                    }
                    if row.response().clicked() {
                        jump = Some(t.time[r]);
                    }
                });
            });
    });
    if let Some(tt) = jump {
        st.shared.center_on(tt + offset);
        rs.followed = st.shared.cursor_t;
    }
    st.rows = rs;
}

/// A file name for message `msg` of the current log: `LOGNAME_MSG`, safe on any system.
pub(crate) fn csv_name(st: &AppState, msg: &str) -> String {
    let log = st.current_log().map(|l| l.name.as_str()).unwrap_or_default();
    format!("{log}_{msg}").chars().map(|c| if c.is_alphanumeric() || "-_".contains(c) { c } else { '_' }).collect()
}

/// `rows` of message `msg` as CSV in `out`, every field (or just `field`), times on the
/// plots' timeline.
pub(crate) fn write_csv(
    log: &Log,
    msg: &str,
    field: Option<&str>,
    rows: &[usize],
    offset: f64,
    out: &std::path::Path,
) -> anyhow::Result<String> {
    let t = log.table(msg).ok_or_else(|| anyhow::anyhow!("no {msg} in the log"))?;
    let fields: Vec<usize> = match field.and_then(|name| t.field_index(name)).filter(|&i| i < t.columns.len()) {
        Some(i) => vec![i],
        None => (0..t.fields.len()).collect(),
    };
    if let Some(input) = &log.path {
        crate::export::not_over_input(input, out)?;
    }
    let style = crate::export::CsvStyle { time_offset: Some(offset), units: true };
    crate::util::write_atomic_with(out, |w| -> anyhow::Result<()> {
        Ok(crate::export::write_message_csv(w, t, &fields, rows.iter().copied(), style, Some(log))?)
    })?;
    Ok(format!("Wrote {} ({} rows)", out.display(), rows.len()))
}

/// The Rows pane's options kept between sessions (its message, field and condition belong to a log).
#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub in_range: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        RowsState::default().prefs()
    }
}

impl RowsState {
    /// The options kept between sessions.
    pub fn prefs(&self) -> Prefs {
        Prefs { in_range: self.in_range }
    }

    pub fn set_prefs(&mut self, p: &Prefs) {
        self.in_range = p.in_range;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use logcore::{Column, FieldMeta, LogFormat};

    fn log() -> Log {
        let mut l = Log::new(LogFormat::DataFlashBin);
        let mk = |name: &str, fields: &[(&str, Vec<f64>)], time: Vec<f64>| MsgTable {
            name: name.into(),
            base: name.into(),
            instance: None,
            fields: fields.iter().map(|(n, _)| FieldMeta { name: n.to_string(), ..Default::default() }).collect(),
            columns: fields.iter().map(|(_, v)| Column::Num(v.clone())).collect(),
            time,
        };
        l.messages.insert("GPS".into(), mk("GPS", &[("Status", vec![3.0, 1.0, 3.0, 2.0])], vec![1.0, 2.0, 3.0, 4.0]));
        l.messages.insert("BAT".into(), mk("BAT", &[("Volt", vec![12.0, 11.0])], vec![0.0, 2.5]));
        l
    }

    #[test]
    fn conditions_pick_rows() {
        let l = log();
        let g = l.table("GPS").unwrap();
        assert_eq!(select(&l, g, "").unwrap(), [0, 1, 2, 3]);
        assert_eq!(select(&l, g, "Status < 3").unwrap(), [1, 3]);
        assert_eq!(select(&l, g, "GPS.Status == 3").unwrap(), [0, 2]);
        // Another message's field, at its last value before each row.
        assert_eq!(select(&l, g, "BAT.Volt < 11.5").unwrap(), [2, 3]);
        assert_eq!(select(&l, g, "Status == 3 && BAT.Volt > 11.5").unwrap(), [0]);
        // The same with the other message's field first: still judged on GPS's own rows.
        assert_eq!(select(&l, g, "BAT.Volt > 11.5 && Status == 3").unwrap(), [0]);
        assert_eq!(select(&l, g, "BAT.Volt > 0 && Status < 3").unwrap(), [1, 3]);
        assert!(select(&l, g, "Nope > 1").is_err());
        assert!(select(&l, g, "1 > 0").is_err());
        assert!(select(&l, g, "Status <").is_err());
    }

    /// Scrolled away from the cursor, the rows stay there while a live log grows; another
    /// condition, or the cursor moved, shows the cursor's row again.
    #[test]
    fn a_live_log_growing_leaves_the_scroll() {
        let log = |n: usize| {
            let mut l = log();
            let t = l.messages.get_mut("GPS").unwrap();
            t.time = (0..n).map(|i| i as f64).collect();
            t.columns = vec![Column::Num((0..n).map(|i| 10_000.0 + i as f64).collect())];
            l
        };
        let mut p = crate::ui_test::Pane::new(log(1000), true, ui);
        p.st.rows.msg = "GPS".into();
        let has = |shown: &[String], i: usize| shown.contains(&(10_000 + i).to_string());
        p.st.shared.cursor_t = Some(500.0);
        let at = p.show(vec![]);
        assert!(has(&at, 500), "at the cursor: {at:?}");
        let away = p.wheel(3000.0);
        assert!(!has(&away, 500), "scrolled away: {away:?}");
        p.st.logs[0].set_log(log(1010));
        let grown = p.show(vec![]);
        assert!(grown.iter().any(|s| s == "1010 of 1010 rows"), "{grown:?}");
        assert!(!has(&grown, 500), "left there: {grown:?}");
        p.st.rows.cond = "Status > 0".into();
        assert!(has(&p.show(vec![]), 500), "another condition");
        p.wheel(3000.0);
        p.st.shared.cursor_t = Some(700.0);
        assert!(has(&p.show(vec![]), 700), "the cursor moved");
    }

    #[test]
    fn the_wheel_scrolls_beside_a_narrow_table() {
        let mut l = log();
        let t = l.messages.get_mut("GPS").unwrap();
        t.time = (0..1000).map(|i| i as f64).collect();
        t.columns = vec![Column::Num((0..1000).map(|i| 10_000.0 + i as f64).collect())];
        let mut p = crate::ui_test::Pane::new(l, false, ui);
        p.st.rows.msg = "GPS".into();
        assert!(p.show(vec![]).contains(&"10000".to_string()));
        let away = p.wheel_at(500.0, -3000.0);
        assert!(!away.contains(&"10000".to_string()), "scrolled: {away:?}");
    }

    /// A column that notes which thread decodes it.
    struct Noted(usize, std::sync::Arc<std::sync::Mutex<Vec<std::thread::ThreadId>>>);

    impl logcore::ColumnSource for Noted {
        fn decode(&self, field: usize) -> Column {
            self.1.lock().unwrap().push(std::thread::current().id());
            Column::Num((0..self.0).map(|i| (field * 1_000_000 + i) as f64).collect())
        }
        fn take(&self, idx: &[usize]) -> std::sync::Arc<dyn logcore::ColumnSource> {
            std::sync::Arc::new(Noted(idx.len(), self.1.clone()))
        }
    }

    /// A large table's fields, the shown ones and a condition's from another message, are
    /// read on a worker; meanwhile the rows of the condition before stay.
    #[test]
    fn a_large_table_is_read_on_a_worker() {
        let threads = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut l = log();
        for name in ["IMU", "ACC"] {
            let src: std::sync::Arc<dyn logcore::ColumnSource> =
                std::sync::Arc::new(Noted(SETTLE_ROWS, threads.clone()));
            let mut t = l.table("GPS").unwrap().clone();
            (t.name, t.base) = (name.into(), name.into());
            t.fields = ["A", "B"].map(|n| FieldMeta { name: n.into(), ..Default::default() }).to_vec();
            t.columns = (0..2).map(|f| Column::lazy(src.clone(), f, SETTLE_ROWS, true)).collect();
            t.time = (0..SETTLE_ROWS).map(|i| i as f64 * 0.001).collect();
            l.messages.insert(name.into(), t);
        }
        let mut p = crate::ui_test::Pane::new(l, false, ui);
        let until = |p: &mut crate::ui_test::Pane, want: &str| {
            for _ in 0..500 {
                let shown = p.show(vec![]);
                if shown.iter().any(|s| s == want) {
                    return shown;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("never showed {want:?}: {:?}", p.show(vec![]));
        };
        p.st.rows.msg = "IMU".into();
        let shown = until(&mut p, "50000 of 50000 rows");
        assert!(shown.contains(&"1000000".to_string()), "field B's first value: {shown:?}");
        p.st.rows.cond = "ACC.A < 10".into();
        until(&mut p, "10 of 50000 rows");
        let on = threads.lock().unwrap().clone();
        assert_eq!(on.len(), 3, "each field once, and only those needed");
        assert!(!on.contains(&std::thread::current().id()), "none on the window's thread");
        // Half a condition is no reason to read a field (unless drawing took that long).
        let typed = std::time::Instant::now();
        p.st.rows.cond = "ACC.B".into();
        p.show(vec![]);
        if typed.elapsed() < crate::util::Settle::<String>::DELAY {
            assert_eq!(threads.lock().unwrap().len(), 3, "read before typing paused");
        }
    }

    #[test]
    fn range_bounds_are_inclusive() {
        let l = log();
        let g = l.table("GPS").unwrap();
        let pass = [0, 1, 2, 3];
        assert_eq!(in_span(g, &pass, (2.0, 3.0)), (1, 3));
        assert_eq!(in_span(g, &pass, (5.0, 6.0)), (4, 4));
        assert_eq!(in_span(g, &[1, 3], (2.5, 9.0)), (1, 2));
    }

    #[test]
    fn write_csv_single_field_only() {
        let mut l = Log::new(LogFormat::DataFlashBin);
        l.messages.insert(
            "GPS".into(),
            MsgTable {
                name: "GPS".into(),
                base: "GPS".into(),
                instance: None,
                fields: vec![
                    FieldMeta { name: "Status".into(), ..Default::default() },
                    FieldMeta { name: "Spd".into(), ..Default::default() },
                ],
                columns: vec![Column::Num(vec![3.0, 4.0]), Column::Num(vec![1.5, 2.5])],
                time: vec![1.0, 2.0],
            },
        );
        let out = std::env::temp_dir().join(format!("strake-rows-single-{}.csv", std::process::id()));
        write_csv(&l, "GPS", Some("Spd"), &[0, 1], 0.0, &out).unwrap();
        let text = std::fs::read_to_string(&out).unwrap();
        let _ = std::fs::remove_file(&out);
        let header = text.lines().next().unwrap();
        assert_eq!(header, "time,Spd");
    }
}
