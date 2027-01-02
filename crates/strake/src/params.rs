//! Parameter table: values, defaults, in-flight changes, comparison against another log
//! or a .param file, and descriptions from ArduPilot's parameter metadata.

use crate::state::AppState;
use egui::RichText;
use egui_extras::{Column, TableBuilder};
use logcore::{fmt_num, VehicleType};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;

#[derive(Clone, Default)]
pub struct ParamMeta {
    pub human: String,
    pub doc: String,
    pub units: String,
    pub range: String,
    pub values: Vec<(String, String)>,
    pub bitmask: Vec<(String, String)>,
    pub read_only: bool,
}

#[derive(Default)]
pub enum Compare {
    #[default]
    None,
    Log(crate::state::LogId),
    /// A parameter file: its name, values, and a number unique to this load (what the
    /// cached rows are keyed on, rather than hashing every value each frame).
    File(String, HashMap<String, f64>, u64),
}

/// Documentation of a vehicle's parameters, by name.
type MetaTable = HashMap<String, ParamMeta>;

/// Whose documentation: a vehicle's, for a firmware release (`4.5.3`), or the latest
/// (None: ArduPilot's master).
type DocsKey = (VehicleType, Option<String>);

/// A download's result: the documentation and whose it is, or why it failed.
type Fetched = Result<(DocsKey, MetaTable), String>;

/// The release a log's firmware is (`ArduCopter V4.5.3 (ee14ff38)` is `4.5.3`); None for
/// development and beta builds, which have no documentation of their own.
pub fn release(firmware: Option<&str>) -> Option<String> {
    // The first word that is V and X.Y.Z: not one that merely starts with V ("ArduPlane VTOL
    // V4.5.3") or with V and a digit (a board's "CubeOrange V2"). A dev or beta build's
    // (V4.7.0-dev) is none.
    firmware?.split_whitespace().find_map(|w| {
        let v = w.strip_prefix('V')?;
        let parts: Vec<&str> = v.split('.').collect();
        (parts.len() == 3 && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())))
            .then(|| v.to_string())
    })
}

#[derive(Default)]
pub struct ParamsState {
    pub filter: String,
    pub only_non_default: bool,
    pub only_diff: bool,
    pub only_changed: bool,
    pub compare: Compare,
    /// New values noted for the parameters, by log.
    pub edits: crate::param_edit::Edits,
    meta: HashMap<DocsKey, MetaTable>,
    /// A download under way: the documentation asked for, and what came (stored under the
    /// key it came for: the latest's when the release has none published).
    meta_rx: Option<(DocsKey, Receiver<Fetched>)>,
    /// The documentation whose download failed, and why (shown only with a log it is for).
    meta_err: Option<(DocsKey, String)>,
    /// Documentation whose saved copy was looked for (read once, not every frame).
    meta_tried: std::collections::HashSet<DocsKey>,
    /// Saved documentation being read and parsed, off the UI thread.
    meta_load: Option<(DocsKey, Receiver<Option<MetaTable>>)>,
    /// The rows shown (parameter names, filtered and sorted) and the total, for what they
    /// were worked out from: redone when that changes, not every frame.
    rows: Option<(RowsKey, Vec<String>, usize)>,
    /// Counts loads of descriptions (which the filter also matches).
    meta_gen: u64,
    /// Releases ArduPilot has published no documentation for (found when downloading, and
    /// remembered beside the saved documentation: see [`unpublished_path`]).
    unpublished: std::collections::HashSet<DocsKey>,
}

/// What the parameter rows depend on: the log (and the one compared with, or the load of
/// the parameter file), the filter and its options, and the descriptions loaded.
#[derive(Clone, PartialEq)]
struct RowsKey {
    log: crate::state::LogKey,
    other: Option<crate::state::LogKey>,
    file: Option<u64>,
    filter: String,
    flags: [bool; 4],
    meta: u64,
    /// The edits' generation, while only the edited parameters are listed.
    edits: Option<u64>,
}

/// Where ArduPilot publishes a vehicle's documentation for each release (none for Blimp).
fn versioned_dir(v: VehicleType) -> Option<&'static str> {
    Some(match v {
        VehicleType::Copter => "Copter",
        VehicleType::Plane => "Plane",
        VehicleType::Rover => "Rover",
        VehicleType::Sub => "Sub",
        VehicleType::Tracker => "Tracker",
        _ => return None,
    })
}

fn vehicle_dir(v: VehicleType) -> Option<&'static str> {
    Some(match v {
        VehicleType::Copter => "ArduCopter",
        VehicleType::Plane => "ArduPlane",
        VehicleType::Rover => "Rover",
        VehicleType::Sub => "ArduSub",
        VehicleType::Tracker => "AntennaTracker",
        VehicleType::Blimp => "Blimp",
        VehicleType::Unknown => return None,
    })
}

fn meta_cache_path(k: &DocsKey) -> Option<PathBuf> {
    let dir = vehicle_dir(k.0)?;
    let name = match &k.1 {
        Some(r) => format!("{dir}-{r}.pdef.xml"),
        None => format!("{dir}.pdef.xml"),
    };
    Some(crate::dirs::cache_dir()?.join("params").join(name))
}

/// A file whose presence says ArduPilot had published no documentation for a release
/// when it was last downloaded: so it says so after a restart too. (Downloading again still
/// asks for the release's first.)
fn unpublished_path(k: &DocsKey) -> Option<PathBuf> {
    k.1.as_ref()?;
    meta_cache_path(k).map(|p| p.with_extension("unpublished"))
}

/// The documentation to look for for a log, best first: its release's, then the latest.
fn docs_keys(v: VehicleType, release: Option<&str>) -> Vec<DocsKey> {
    let mut keys = Vec::new();
    if let (Some(r), Some(_)) = (release, versioned_dir(v)) {
        keys.push((v, Some(r.to_string())));
    }
    keys.push((v, None));
    keys
}

pub fn parse_pdef(xml: &str) -> HashMap<String, ParamMeta> {
    let mut out = HashMap::new();
    let Ok(doc) = roxmltree::Document::parse(xml) else {
        return out;
    };
    for p in doc.descendants().filter(|n| n.has_tag_name("param")) {
        let Some(name) = p.attribute("name") else {
            continue;
        };
        let name = name.rsplit(':').next().unwrap_or(name).to_string();
        let mut m = ParamMeta {
            human: p.attribute("humanName").unwrap_or("").to_string(),
            doc: p.attribute("documentation").unwrap_or("").to_string(),
            ..Default::default()
        };
        for c in p.children().filter(|c| c.is_element()) {
            if c.has_tag_name("field") {
                let t = c.text().unwrap_or("").to_string();
                match c.attribute("name") {
                    Some("Units") => m.units = t,
                    Some("Range") => m.range = t,
                    Some("ReadOnly") => m.read_only = t.trim().eq_ignore_ascii_case("true"),
                    _ => {}
                }
            } else if c.has_tag_name("values") || c.has_tag_name("bitmask") {
                let list: Vec<(String, String)> = c
                    .children()
                    .filter(|v| v.is_element())
                    .map(|v| (v.attribute("code").unwrap_or("").to_string(), v.text().unwrap_or("").to_string()))
                    .collect();
                if c.has_tag_name("values") {
                    m.values = list;
                } else {
                    m.bitmask = list;
                }
            }
        }
        out.insert(name, m);
    }
    out
}

/// Parse a .param / .parm file ("NAME,VALUE", "NAME VALUE" or tab-separated; '#' comments),
/// or QGroundControl's .params ("SYSTEM COMPONENT NAME VALUE TYPE").
pub fn parse_param_file(s: &str) -> HashMap<String, f64> {
    s.lines()
        .filter_map(|l| {
            let l = l.split('#').next()?.trim();
            let mut it = l.split(|c: char| c == ',' || c.is_whitespace()).filter(|x| !x.is_empty());
            let mut n = it.next()?;
            // No parameter's name is a number: these are QGroundControl's ids.
            if n.parse::<u8>().is_ok() {
                it.next()?.parse::<u8>().ok()?;
                n = it.next()?;
            }
            let v = it.next()?.parse().ok()?;
            Some((n.to_string(), v))
        })
        .collect()
}

impl ParamsState {
    /// Stand in for downloaded descriptions (the latest's).
    #[cfg(test)]
    pub fn set_docs(&mut self, v: VehicleType, xml: &str) {
        self.meta.insert((v, None), parse_pdef(xml));
        self.meta_gen += 1;
    }

    /// Read the saved documentation for a log once, on a worker: it is megabytes of XML.
    /// Its release's and the latest are looked for (the latest stands in until the
    /// release's is downloaded).
    fn ensure_meta(&mut self, keys: &[DocsKey], ctx: &egui::Context) {
        if let Some((lv, rx)) = &self.meta_load {
            match rx.try_recv() {
                Ok(m) => {
                    // A download finished meanwhile is newer: keep it.
                    if let Some(m) = m.filter(|_| !self.meta.contains_key(lv)) {
                        self.meta.insert(lv.clone(), m);
                        self.meta_gen += 1;
                    }
                    self.meta_load = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.meta_load = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        if self.meta_load.is_some() {
            return;
        }
        // The best not yet looked for, unless a better one is loaded already: the latest
        // (several megabytes parsed) isn't read beside the release's own.
        let Some(k) = keys.iter().take_while(|k| !self.meta.contains_key(*k)).find(|k| !self.meta_tried.contains(*k))
        else {
            return;
        };
        self.meta_tried.insert(k.clone());
        if unpublished_path(k).is_some_and(|p| p.exists()) {
            self.unpublished.insert(k.clone());
        }
        let Some(p) = meta_cache_path(k) else { return };
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let m = std::fs::read_to_string(&p).ok().map(|s| parse_pdef(&s)).filter(|m| !m.is_empty());
            let _ = tx.send(m);
            ctx.request_repaint();
        });
        self.meta_load = Some((k.clone(), rx));
    }

    /// Download the documentation for `want`: a release's from ArduPilot's versioned
    /// documentation, or (not published, or `want` is the latest) the latest.
    fn fetch_meta(&mut self, want: DocsKey, ctx: egui::Context) {
        let Some(dir) = vehicle_dir(want.0) else { return };
        let (tx, rx) = std::sync::mpsc::channel();
        self.meta_rx = Some((want.clone(), rx));
        self.meta_err = None;
        let latest = format!("https://autotest.ardupilot.org/Parameters/{dir}/apm.pdef.xml");
        let versioned = match (&want.1, versioned_dir(want.0)) {
            (Some(r), Some(vd)) => {
                Some(format!("https://autotest.ardupilot.org/Parameters/versioned/{vd}/stable-{r}/apm.pdef.xml"))
            }
            _ => None,
        };
        std::thread::spawn(move || {
            let r = crate::util::guarded("The download", || {
                (|| -> anyhow::Result<(DocsKey, MetaTable)> {
                    let found = match &versioned {
                        Some(url) => crate::net::get_text_opt(url, 64 << 20)?.map(|x| (want.clone(), x)),
                        None => None,
                    };
                    let (key, xml) = match found {
                        Some(f) => f,
                        None => ((want.0, None), crate::net::get_text(&latest, 64 << 20)?),
                    };
                    let m = parse_pdef(&xml);
                    anyhow::ensure!(!m.is_empty(), "no parameters in metadata");
                    if let Some(p) = meta_cache_path(&key) {
                        if let Some(dir) = p.parent() {
                            let _ = std::fs::create_dir_all(dir);
                        }
                        let _ = crate::util::write_atomic(&p, xml.as_bytes());
                    }
                    Ok((key, m))
                })()
                .map_err(|e| format!("{e:#}"))
            });
            let _ = tx.send(r);
            ctx.request_repaint();
        });
    }
}

pub fn ui(ui: &mut egui::Ui, st: &mut AppState) {
    if st.logs.is_empty() {
        crate::util::empty_pane(ui, crate::util::NO_LOG);
        return;
    }
    let mut ps = std::mem::take(&mut st.params);
    let li = st.current;
    let id = st.logs[li].id;
    let log = st.logs[li].log.clone();
    let vehicle = log.vehicle;
    let rel = release(log.firmware.as_deref());
    let keys = docs_keys(vehicle, rel.as_deref());
    // A time of this log as the plots' clock writes it (Time: elapsed, UTC, boot…).
    let clock = st.clock();
    let offset = st.to_timeline(0.0);
    let show = |t: f64| clock.fmt(t + offset);
    ps.ensure_meta(&keys, ui.ctx());
    if let Some((want, rx)) = &ps.meta_rx {
        match rx.try_recv() {
            Ok(r) => {
                match r {
                    Ok((got, m)) => {
                        // The release has none published: the latest stands for it.
                        let marker = unpublished_path(want);
                        if got != *want {
                            ps.meta_tried.insert(want.clone());
                            ps.unpublished.insert(want.clone());
                            if let Some(p) = marker {
                                let _ = crate::util::write_atomic(&p, b"");
                            }
                        } else if let Some(p) = marker {
                            ps.unpublished.remove(want);
                            let _ = std::fs::remove_file(p);
                        }
                        ps.meta.insert(got, m);
                        ps.meta_gen += 1;
                    }
                    Err(e) => ps.meta_err = Some((want.clone(), e)),
                }
                ps.meta_rx = None;
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                ps.meta_err = Some((want.clone(), "the download stopped".into()));
                ps.meta_rx = None;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
    }

    // Telemetry logs, and logs from firmware that doesn't log defaults (PARM.Default), can't
    // tell a non-default value: the filter is off for them, and the choice is kept for the
    // next log.
    let has_defaults = log.params.values().any(|p| p.default.is_some());
    const NO_DEFAULTS: &str = "This log doesn't record parameter defaults (telemetry logs and older firmware don't)";
    let non_default_wanted = ps.only_non_default;
    if !has_defaults {
        ps.only_non_default = false;
    }
    // (wrapped: a narrow pane would cut the row off)
    ui.horizontal_wrapped(|ui| {
        ui.add(egui::TextEdit::singleline(&mut ps.filter).hint_text("Filter (fuzzy, *, ?)").desired_width(160.0));
        ui.add_enabled(has_defaults, egui::Checkbox::new(&mut ps.only_non_default, "Non-default only"))
            .on_disabled_hover_text(NO_DEFAULTS);
        ui.checkbox(&mut ps.only_changed, "Changed in log")
            .on_hover_text("Parameters that changed during the log, including the firmware's own updates (gray)");
        ui.separator();
        // The compared log was closed, or is now the one shown: nothing to compare with.
        if let Compare::Log(id) = ps.compare {
            if st.log_index(id).is_none_or(|i| i == li) {
                ps.compare = Compare::None;
            }
        }
        let label = match &ps.compare {
            Compare::None => "Compare: none".to_string(),
            Compare::Log(id) => match st.log_index(*id) {
                Some(i) => format!("Compare: #{} {}", i + 1, st.logs[i].name),
                None => "Compare: (closed log)".to_string(),
            },
            Compare::File(n, ..) => format!("Compare: {n}"),
        };
        crate::plot::toolbar_menu(ui, true, &label, |ui| {
            if ui.button("None").clicked() {
                ps.compare = Compare::None;
                ui.close();
            }
            for (i, l) in st.logs.iter().enumerate() {
                if i != li && ui.button(format!("Log #{} {}", i + 1, l.name)).clicked() {
                    ps.compare = Compare::Log(l.id);
                    ui.close();
                }
            }
            if ui.button("Parameter file…").clicked() {
                ui.close();
                if let Some(p) = crate::dialogs::dialog(crate::dialogs::Dir::Open)
                    .add_filter("Parameters", &["param", "parm", "params", "txt"])
                    .pick_file()
                    .inspect(|p| crate::dialogs::used(crate::dialogs::Dir::Open, p))
                {
                    match std::fs::read_to_string(&p).map(|s| parse_param_file(&s)) {
                        Ok(values) if values.is_empty() => {
                            st.notices.push((format!("{} holds no parameters", p.display()), true))
                        }
                        Ok(values) => {
                            static LOADS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                            ps.compare = Compare::File(
                                p.file_name()
                                    .map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().to_string()),
                                values,
                                LOADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                            )
                        }
                        Err(e) => st.notices.push((format!("Could not read {}: {e}", p.display()), true)),
                    }
                }
            }
        });
        if !matches!(ps.compare, Compare::None) {
            ui.checkbox(&mut ps.only_diff, "Differences only");
        }
        ui.separator();
        // (counted here while the column that shows them is off)
        let edit = match ps.edits.count(id) {
            n if n > 0 && !ps.edits.on => format!("Edit ({n})"),
            _ => "Edit".to_string(),
        };
        ui.checkbox(&mut ps.edits.on, edit).on_hover_text(
            "Note new values for parameters, to save as a .param file. Neither the log nor the vehicle is changed.",
        );
        // (no separator: Export is what the new values are for)
        crate::plot::toolbar_menu(ui, true, "Export", |ui| {
            let stem = st.logs[li].name.rsplit_once('.').map_or(st.logs[li].name.clone(), |(a, _)| a.to_string());
            // The cursor, in this log's own time, when the log has changes to tell apart.
            let at = st.shared.cursor_t.map(|t| st.to_log_time(t)).filter(|_| !log.param_changes.is_empty());
            // (name and value rows, suggested file name, what they are)
            type Export<'a> = (Vec<(&'a str, f64)>, String, &'static str);
            let mut pick: Option<Export> = None;
            if ui.button("All parameters…").on_hover_text("Their values at the end of the log").clicked() {
                ui.close();
                let rows = log.params.values().map(|p| (p.name.as_str(), p.value)).collect();
                pick = Some((rows, stem.clone(), "parameters"));
            }
            if let Some(t) = at {
                if ui
                    .button("All parameters at the cursor…")
                    .on_hover_text(format!(
                        "Their values in effect at {} (a parameter not logged yet by then: its first value)",
                        show(t)
                    ))
                    .clicked()
                {
                    ui.close();
                    let rows = log
                        .params
                        .values()
                        .map(|p| (p.name.as_str(), p.value_at(t).or(p.history.first().map(|h| h.1)).unwrap_or(p.value)))
                        .collect();
                    pick = Some((rows, format!("{stem}_at_{t:.0}s"), "parameters at the cursor"));
                }
            }
            if ui
                .add_enabled(has_defaults, egui::Button::new("Non-default only…"))
                .on_hover_text("Export only parameters that differ from their default value")
                .on_disabled_hover_text(NO_DEFAULTS)
                .clicked()
            {
                ui.close();
                let rows: Vec<(&str, f64)> = log
                    .params
                    .values()
                    .filter(|p| p.default.is_some_and(|d| !same(d, p.value)))
                    .map(|p| (p.name.as_str(), p.value))
                    .collect();
                if rows.is_empty() {
                    st.notices.push(("No non-default parameters to export".into(), false));
                } else {
                    pick = Some((rows, format!("{stem}_nondefault"), "non-default parameters"));
                }
            }
            if ui
                .add_enabled(ps.edits.count(id) > 0, egui::Button::new("Edited only…"))
                .on_hover_text("Export only the parameters given a new value here, with that value")
                .on_disabled_hover_text(NO_EDITS)
                .clicked()
            {
                ui.close();
                save_edited(st, &ps, id);
            }
            if ui
                .button("Minimal configuration…")
                .on_hover_text(
                    "The parameters without what belongs to this vehicle alone (calibrations, sensor \
                     IDs, RC setup and the like), to set up another airframe like it",
                )
                .clicked()
            {
                ui.close();
                st.export_minimal = Some(crate::minimal_params::Dialog::new(st.logs[li].id, &log));
            }
            if let Some((rows, name, what)) = pick {
                let text: String = rows.iter().map(|(n, v)| format!("{n},{}\n", *v as f32)).collect();
                save(st, &name, &text, &format!("{} {what}", rows.len()));
            }
        });
        if vehicle_dir(vehicle).is_some() {
            let shown = keys.iter().find(|k| ps.meta.contains_key(*k));
            let busy = ps.meta_rx.is_some();
            let txt = if busy {
                "Downloading…"
            } else if shown == keys.first() && shown.is_some() {
                "Refresh descriptions"
            } else {
                "Download descriptions"
            };
            let what = match &keys[0].1 {
                Some(r) => format!(
                    "the descriptions for {r}, this log's firmware (or the latest, if ArduPilot hasn't published them)"
                ),
                None => "the latest descriptions".to_string(),
            };
            if ui
                .add_enabled(!busy, egui::Button::new(txt))
                .on_hover_text(format!("Fetch {what} from autotest.ardupilot.org (kept on this computer)"))
                .clicked()
            {
                ps.fetch_meta(keys[0].clone(), ui.ctx().clone());
            }
            if let Some(k) = shown {
                let note = match (&k.1, &keys[0].1) {
                    (Some(r), _) => format!("Descriptions: {r}"),
                    (None, Some(r)) if ps.unpublished.contains(&keys[0]) => {
                        format!("Descriptions: latest ({r} not published)")
                    }
                    (None, Some(r)) => format!("Descriptions: latest (download for {r})"),
                    (None, None) => "Descriptions: latest".to_string(),
                };
                ui.weak(note).on_hover_text(
                    "Which firmware's documentation the descriptions, value names and bit meanings come from",
                );
            }
        }
    });
    // (the error of this log's documentation: another log's is not this one's)
    if let Some((_, e)) = ps.meta_err.as_ref().filter(|(k, _)| *k == keys[0]) {
        ui.colored_label(ui.visuals().error_fg_color, format!("Description download failed: {e}"));
    }

    // The other side of a comparison, looked up in place (no per-frame copies).
    let other_log = match &ps.compare {
        Compare::Log(id) => st.log(*id).map(|l| l.log.clone()),
        _ => None,
    };
    let comparing = match &ps.compare {
        Compare::None => false,
        Compare::Log(_) => other_log.is_some(),
        Compare::File(..) => true,
    };
    let other_val = |name: &str| -> Option<f64> {
        match &ps.compare {
            Compare::Log(_) => other_log.as_ref()?.params.get(name).map(|p| p.value),
            Compare::File(_, m, _) => m.get(name).copied(),
            Compare::None => None,
        }
    };
    let empty = HashMap::new();
    let meta = keys.iter().find_map(|k| ps.meta.get(k)).unwrap_or(&empty);
    let edited_only = ps.edits.on && ps.edits.only;
    let key = RowsKey {
        log: st.logs[li].data_key(),
        other: match &ps.compare {
            Compare::Log(id) => st.log(*id).map(|l| l.data_key()),
            _ => None,
        },
        file: match &ps.compare {
            Compare::File(_, _, load) => Some(*load),
            _ => None,
        },
        filter: ps.filter.trim().to_string(),
        flags: [ps.only_non_default, ps.only_changed, ps.only_diff, edited_only],
        meta: ps.meta_gen,
        edits: edited_only.then(|| ps.edits.generation()),
    };
    if ps.rows.as_ref().is_none_or(|(k, ..)| *k != key) {
        let (names, total) = row_names(&log, &ps, other_log.as_deref(), comparing, meta, edited_only.then_some(id));
        ps.rows = Some((key, names, total));
    }
    let (_, names, total) = ps.rows.as_ref().unwrap();
    let total = *total;
    let edits = &mut ps.edits;
    let editing = edits.on;
    let live = st.logs.iter().any(|l| l.is_live());
    let firmware = crate::filter_sim::firmware_version(&log);
    // Looked up only for the rows on screen.
    let row_at = |k: usize| {
        let n = names[k].as_str();
        (n, log.params.get(n), if comparing { other_val(n) } else { None })
    };

    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(format!("{} of {} parameters", names.len(), total)).small().weak());
        if let Some(link) = st.logs[li].live.as_ref().filter(|l| l.running()) {
            live_line(ui, link);
        }
        if editing {
            edit_line(ui, edits, id, live);
        }
    });

    let non_default_color = crate::theme::highlight(ui.visuals());
    let dark = ui.visuals().dark_mode;
    // The value in effect at the cursor, when the log has changes to tell apart.
    let cursor = st.shared.cursor_t.map(|t| st.to_log_time(t)).filter(|_| !log.param_changes.is_empty());
    let mut jump = None;
    let across = ui.available_rect_before_wrap().x_range();
    // Column widths are remembered per column layout (the optional columns come and go).
    let mut table = TableBuilder::new(ui)
        .id_salt(("params-table", cursor.is_some(), comparing, editing))
        // Cell contents side by side: stacked, the change button below a value would sit
        // in the next parameter's row.
        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
        .striped(true)
        .column(Column::initial(190.0).resizable(true))
        .column(Column::initial(110.0).resizable(true));
    if editing {
        table = table.column(Column::initial(130.0).resizable(true).clip(true));
    }
    if cursor.is_some() {
        table = table.column(Column::initial(90.0).resizable(true));
    }
    table = table.column(Column::initial(90.0).resizable(true));
    if comparing {
        table = table.column(Column::initial(90.0).resizable(true));
    }
    table
        .column(Column::remainder())
        .header(18.0, |mut h| {
            h.col(|ui| {
                ui.strong("Name");
            });
            h.col(|ui| {
                ui.strong("Value").on_hover_text("At the end of the log");
            });
            if editing {
                h.col(|ui| {
                    ui.strong("New value").on_hover_text("Click in this column to enter one. The log isn't changed.");
                });
            }
            if let Some(t) = cursor {
                h.col(|ui| {
                    ui.strong("At cursor").on_hover_text(format!("In effect at {}", show(t)));
                });
            }
            h.col(|ui| {
                ui.strong("Default");
            });
            if comparing {
                h.col(|ui| {
                    ui.strong("Compare");
                });
            }
            h.col(|ui| {
                ui.strong("Description");
            });
        })
        .body(|body| {
            body.rows(18.0, names.len(), |mut row| {
                let (name, p, o) = row_at(row.index());
                let m = meta.get(name);
                let non_default = p.is_some_and(|p| p.default.is_some_and(|d| !same(d, p.value)));
                row.col(|ui| {
                    let mut t = RichText::new(name).monospace();
                    if non_default {
                        t = t.color(non_default_color);
                    }
                    let r = ui.label(t);
                    if let (Some(m), Some(p)) = (m, p) {
                        r.on_hover_ui(|ui| meta_tooltip(ui, p, m, firmware));
                    }
                });
                row.col(|ui| match p {
                    Some(p) => {
                        let mut s = fmt_num(p.value);
                        if let Some(n) = m.and_then(|m| crate::param_edit::value_name(m, p.value)) {
                            s = format!("{s} ({n})");
                        }
                        let r = ui.label(RichText::new(s).monospace());
                        if let Some(m) = m.filter(|m| !m.bitmask.is_empty()) {
                            r.on_hover_ui(|ui| bits_ui(ui, crate::param_edit::mask_value(p, m, firmware), m));
                        }
                        if p.history.len() > 1 {
                            // Changed during the log: the menu lists each value; click to move
                            // the cursor there. Gray for the firmware's own updates.
                            let auto = log.is_automatic_param(name);
                            let c =
                                if auto { crate::util::auto_param_color(dark) } else { crate::util::param_color(dark) };
                            let n = p.history.len() - 1;
                            let hint = if auto {
                                format!("Updated {n}× by the firmware during the log")
                            } else {
                                format!("Changed {n}× during the log")
                            };
                            ui.menu_button(RichText::new(format!("↻{n}")).color(c).small(), |ui| {
                                ui.label(RichText::new(&hint).weak());
                                for (k, (t, v)) in p.history.iter().enumerate() {
                                    let what = if k == 0 { "first logged" } else { "changed to" };
                                    let text = format!("{}  {what} {}", show(*t), fmt_num(*v));
                                    if ui.button(RichText::new(text).monospace()).clicked() {
                                        jump = Some(*t);
                                        ui.close();
                                    }
                                }
                            })
                            .response
                            .on_hover_text(format!("{hint}; click for the values and times"));
                        }
                    }
                    None => {
                        ui.label(RichText::new("—").weak()).on_hover_text("Not in this log");
                    }
                });
                if editing {
                    row.col(|ui| match p {
                        Some(p) => crate::param_edit::cell(ui, edits, id, p, m, firmware, across),
                        None => {
                            ui.label(RichText::new("—").weak()).on_hover_text("Not in this log");
                        }
                    });
                }
                if let Some(t) = cursor {
                    row.col(|ui| match p.map(|p| (p.value_at(t), p.value)) {
                        Some((Some(v), last)) if same(v, last) => {
                            ui.label(RichText::new(fmt_num(v)).monospace().weak());
                        }
                        Some((Some(v), _)) => {
                            let auto = log.is_automatic_param(name);
                            let c =
                                if auto { crate::util::auto_param_color(dark) } else { crate::util::param_color(dark) };
                            ui.label(RichText::new(fmt_num(v)).monospace().color(c))
                                .on_hover_text("Different from the value at the end of the log");
                        }
                        _ => {
                            ui.label(RichText::new("—").weak()).on_hover_text("Not logged yet at the cursor");
                        }
                    });
                }
                row.col(|ui| {
                    ui.label(
                        RichText::new(p.and_then(|p| p.default).map(fmt_num).unwrap_or_default()).monospace().weak(),
                    );
                });
                if comparing {
                    row.col(|ui| match (o, p) {
                        (Some(v), Some(p)) if same(v, p.value) => {
                            ui.label(RichText::new(fmt_num(v)).monospace().weak());
                        }
                        (Some(v), _) => {
                            ui.label(RichText::new(fmt_num(v)).monospace().color(ui.visuals().error_fg_color));
                        }
                        (None, _) => {
                            ui.label(RichText::new("—").weak());
                        }
                    });
                }
                row.col(|ui| {
                    if let Some(m) = m {
                        ui.label(RichText::new(&m.human).weak());
                    }
                });
            });
        });
    if let Some(t) = jump {
        st.shared.center_on(st.to_timeline(t));
    }
    if !has_defaults {
        ps.only_non_default = non_default_wanted;
    }
    st.params = ps;
}

pub const NO_EDITS: &str = "No parameter has a new value: enter some in Parameters, with Edit ticked";
const NOT_SENT: &str =
    "Not sent to the vehicle: use Export → Edited only…, then load the file with your ground station.";

/// Beside the count of a live log's parameters: to download them all. Until then it has only
/// those the vehicle happened to send, mostly as they changed.
fn live_line(ui: &mut egui::Ui, link: &crate::live::Link) {
    use crate::live::download::ParamsState;
    ui.separator();
    let state = link.params_state();
    if state.active() {
        if ui.button("Stop").on_hover_text("Stop downloading the parameters").clicked() {
            link.download_params(false);
        }
        ui.weak(match state {
            ParamsState::Running { got, about } if about > 0 => {
                // (about: the vehicle gives an estimate, which may fall short)
                format!("Downloading parameters… {}%", (got * 100 / about).min(99))
            }
            ParamsState::Running { .. } => "Downloading parameters…".into(),
            // Not begun: why, if not just for the link's thread to take it up.
            _ if link.reconnecting() => "Waiting for the connection…".into(),
            _ if crate::live::download_lock(&link.downloads).busy() => "Waiting for the log download to end…".into(),
            _ => "Starting the parameter download…".into(),
        });
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
        return;
    }
    let label = if state == ParamsState::Done { "Refresh parameters" } else { "Download parameters" };
    let vehicle = crate::live::lock(&link.rates).vehicle.is_some();
    if ui
        .add_enabled(vehicle, egui::Button::new(label))
        .on_hover_text("Read every parameter from the vehicle, with its default, over this connection")
        .on_disabled_hover_text("No vehicle heard yet")
        .clicked()
    {
        link.download_params(true);
    }
    match state {
        ParamsState::Failed(why) => {
            ui.colored_label(ui.visuals().error_fg_color, format!("Parameter download failed: {why}"));
        }
        ParamsState::Done => {}
        _ => {
            ui.weak("Only those the vehicle has sent so far");
        }
    }
}

/// Beside the count, once parameters have new values: what to do with them. With a vehicle
/// connected (`live`), also that they don't reach it: a ground station's would.
fn edit_line(ui: &mut egui::Ui, e: &mut crate::param_edit::Edits, id: crate::state::LogId, live: bool) {
    // (as tall without the controls: the first edit would move the table)
    ui.set_min_height(ui.spacing().interact_size.y);
    let n = e.count(id);
    // (ticked with none left, it must stay, to be cleared)
    if n > 0 || e.only {
        ui.separator();
        ui.checkbox(&mut e.only, format!("Edited only ({n})"));
    }
    if n > 0 {
        crate::plot::toolbar_menu(ui, true, "Discard", |ui| {
            if ui.button("Discard all new values").clicked() {
                e.discard(id);
                ui.close();
            }
        });
        if live {
            ui.colored_label(ui.visuals().warn_fg_color, NOT_SENT);
        }
    }
}

/// Ask where to save a `.param` file, and save it. `what` is what it holds.
fn save(st: &mut AppState, name: &str, text: &str, what: &str) {
    let Some(p) = crate::plot_export::save_dialog(name, "Parameters", "param") else { return };
    st.notices.push(match crate::util::write_atomic(&p, text.as_bytes()) {
        Ok(()) => (format!("Exported {what} to {}", p.display()), false),
        Err(e) => (format!("Could not write {}: {e}", p.display()), true),
    });
}

fn save_edited(st: &mut AppState, ps: &ParamsState, id: crate::state::LogId) {
    let Some(l) = st.log(id) else { return };
    let stem = l.name.rsplit_once('.').map_or(l.name.as_str(), |(a, _)| a);
    let (name, n) = (format!("{stem}_edited"), ps.edits.count(id));
    save(st, &name, &ps.edits.param_text(id), &format!("{n} edited parameter{}", if n == 1 { "" } else { "s" }));
}

/// Export the current log's edited parameters (the command palette's).
pub fn export_edited(st: &mut AppState) {
    let Some(id) = st.current_log().map(|l| l.id) else { return };
    let ps = std::mem::take(&mut st.params);
    save_edited(st, &ps, id);
    st.params = ps;
}

pub(crate) fn same(a: f64, b: f64) -> bool {
    // Parameters are stored as float32 on the vehicle.
    (a as f32) == (b as f32)
}

fn meta_tooltip(ui: &mut egui::Ui, p: &logcore::Param, m: &ParamMeta, firmware: Option<(u32, u32)>) {
    ui.set_max_width(420.0);
    ui.strong(format!("{} — {}", p.name, m.human));
    ui.label(&m.doc);
    if !m.units.is_empty() {
        ui.label(format!("Units: {}", m.units));
    }
    if !m.range.is_empty() {
        ui.label(format!("Range: {}", m.range));
    }
    if !m.values.is_empty() {
        ui.label(m.values.iter().map(|(c, n)| format!("{c}: {n}")).collect::<Vec<_>>().join("\n"));
    }
    if !m.bitmask.is_empty() {
        bits_ui(ui, crate::param_edit::mask_value(p, m, firmware), m);
    }
}

/// A bitmask's bits, one a line: set bits with a large green square and their meaning at
/// full strength, the rest with an outline square and faint.
pub(crate) fn bits_ui(ui: &mut egui::Ui, value: f64, m: &ParamMeta) {
    let (bits, unnamed) = bits(value, m);
    let mut lines: Vec<(bool, String)> = bits.into_iter().map(|(set, b, n)| (set, format!("bit {b}: {n}"))).collect();
    if !unnamed.is_empty() {
        lines.push((true, format!("also set, not documented: bit {}", ranges(&unnamed))));
    }
    crate::util::bit_lines(ui, &lines);
}

/// Bits in order, runs of three or more shortened: `3, 6–31`.
fn ranges(bits: &[u32]) -> String {
    let runs = bits.chunk_by(|a, b| a + 1 == *b).flat_map(|run| match run {
        [a, _, .., b] => vec![format!("{a}–{b}")],
        few => few.iter().map(u32::to_string).collect(),
    });
    runs.collect::<Vec<_>>().join(", ")
}

/// A bitmask's documented bits, each with whether it is set, and the set bits the
/// documentation doesn't name.
fn bits(value: f64, m: &ParamMeta) -> (Vec<(bool, String, String)>, Vec<u32>) {
    // Bitmask parameters are integers of up to 32 bits (AP_Param's largest); negative values
    // (e.g. -1 = all bits) map to two's complement.
    let v = if value.is_finite() { value as i64 as u32 } else { 0 };
    let mut named = 0u32;
    let list = m
        .bitmask
        .iter()
        .map(|(b, n)| {
            let bit = b.parse::<u32>().ok().filter(|&b| b < 32);
            if let Some(b) = bit {
                named |= 1 << b;
            }
            (bit.is_some_and(|b| v & (1 << b) != 0), b.clone(), n.clone())
        })
        .collect();
    let unnamed = (0..32).filter(|b| v & !named & (1 << b) != 0).collect();
    (list, unnamed)
}

/// The parameters to show, by name, filtered and in order, and how many there are in all:
/// every parameter of `log`, plus (when comparing) those only on the other side.
fn row_names(
    log: &logcore::Log,
    ps: &ParamsState,
    other_log: Option<&logcore::Log>,
    comparing: bool,
    meta: &HashMap<String, ParamMeta>,
    edited_only: Option<crate::state::LogId>,
) -> (Vec<String>, usize) {
    let f = ps.filter.trim();
    let other_val = |name: &str| -> Option<f64> {
        match &ps.compare {
            Compare::Log(_) => other_log?.params.get(name).map(|p| p.value),
            Compare::File(_, m, _) => m.get(name).copied(),
            Compare::None => None,
        }
    };
    // Rows: every parameter of this log, plus (when comparing) those only on the other side.
    let mut names: Vec<&str> = log.params.keys().map(String::as_str).collect();
    if comparing {
        let extra: Vec<&str> = match &ps.compare {
            Compare::Log(_) => other_log.map(|o| o.params.keys().map(String::as_str).collect()).unwrap_or_default(),
            Compare::File(_, m, _) => m.keys().map(String::as_str).collect(),
            Compare::None => Vec::new(),
        };
        names.extend(extra.into_iter().filter(|n| !log.params.contains_key(*n)));
        names.sort_unstable();
    }
    let total = names.len();
    type ParamRow<'a> = (&'a str, Option<&'a logcore::Param>, Option<f64>);
    let fuzzy = crate::util::Fuzzy::new(f);
    let mut scored_rows: Vec<(i32, ParamRow<'_>)> = names
        .into_iter()
        .map(|n| (n, log.params.get(n), if comparing { other_val(n) } else { None }))
        .filter_map(|row @ (n, _, _)| {
            if f.is_empty() {
                return Some((0, row));
            }
            let by_name = fuzzy.score(n);
            let by_human = meta.get(n).and_then(|m| fuzzy.score(&m.human));
            let score = match (by_name, by_human) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (a, b) => a.or(b),
            }?;
            Some((score, row))
        })
        .filter(|(_, (_, p, _))| {
            !ps.only_non_default || p.is_some_and(|p| p.default.is_some_and(|d| !same(d, p.value)))
        })
        .filter(|(_, (n, ..))| edited_only.is_none_or(|id| ps.edits.lists(id, n)))
        .filter(|(_, (_, p, _))| !ps.only_changed || p.is_some_and(|p| p.history.len() > 1))
        .filter(|(_, (_, p, o))| {
            !(comparing && ps.only_diff)
                || match (p, o) {
                    (Some(p), Some(o)) => !same(p.value, *o),
                    _ => true,
                }
        })
        .collect();
    if !f.is_empty() {
        scored_rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1 .0.cmp(b.1 .0)));
    }
    (scored_rows.into_iter().map(|(_, (n, ..))| n.to_string()).collect(), total)
}

#[cfg(test)]
mod tests {
    use super::{bits, docs_keys, meta_cache_path, release, unpublished_path, ParamMeta};
    use logcore::VehicleType;

    /// A release found unpublished is marked beside where its documentation would be
    /// saved; the latest, which is always published, never is.
    #[test]
    fn an_unpublished_release_is_marked_beside_its_documentation() {
        let k = (VehicleType::Copter, Some("4.6.3".to_string()));
        let (Some(doc), Some(mark)) = (meta_cache_path(&k), unpublished_path(&k)) else {
            return; // no cache folder in this environment
        };
        assert_eq!(doc.parent(), mark.parent());
        assert_eq!(mark.file_name().unwrap(), "ArduCopter-4.6.3.pdef.unpublished");
        assert_eq!(unpublished_path(&(VehicleType::Copter, None)), None);
    }

    #[test]
    fn firmware_release_from_its_version_string() {
        assert_eq!(release(Some("ArduCopter V4.5.3 (ee14ff38)")).as_deref(), Some("4.5.3"));
        assert_eq!(release(Some("ArduPlane V4.7.1")).as_deref(), Some("4.7.1"));
        assert_eq!(release(Some("ArduPlane VTOL V4.5.3")).as_deref(), Some("4.5.3"));
        assert_eq!(release(Some("CubeOrange V2 ArduCopter V4.5.3")).as_deref(), Some("4.5.3"), "a board's V2 first");
        assert_eq!(release(Some("Pixhawk V3X ArduPlane V4.6.2")).as_deref(), Some("4.6.2"));
        // Development and beta builds have no documentation of their own.
        assert_eq!(release(Some("ArduCopter V4.8.0-dev (f2a1b3c4)")), None);
        assert_eq!(release(Some("ArduCopter V4.7.0-beta2")), None);
        assert_eq!(release(Some("ArduCopter")), None);
        assert_eq!(release(None), None);
    }

    #[test]
    fn a_release_s_descriptions_first_then_the_latest() {
        let r = Some("4.5.3");
        assert_eq!(
            docs_keys(VehicleType::Copter, r),
            vec![(VehicleType::Copter, Some("4.5.3".to_string())), (VehicleType::Copter, None)]
        );
        // Blimp has no versioned documentation; a development build has no release.
        assert_eq!(docs_keys(VehicleType::Blimp, r), vec![(VehicleType::Blimp, None)]);
        assert_eq!(docs_keys(VehicleType::Copter, None), vec![(VehicleType::Copter, None)]);
    }

    #[test]
    fn bits_marked_with_their_meanings() {
        let m = ParamMeta {
            bitmask: vec![
                ("0".into(), "ATTITUDE_FAST".into()),
                ("1".into(), "ATTITUDE_MED".into()),
                ("2".into(), "GPS".into()),
            ],
            ..Default::default()
        };
        let set: Vec<bool> = bits(5.0, &m).0.iter().map(|x| x.0).collect();
        assert_eq!(set, [true, false, true]);
        assert_eq!(bits(5.0, &m).0[2], (true, "2".to_string(), "GPS".to_string()));
        assert!(bits(5.0, &m).1.is_empty());
        // Bits set that the documentation doesn't name are listed, not dropped.
        let (list, unnamed) = bits(2.0 + 8.0 + 64.0, &m);
        assert_eq!(list.iter().map(|x| x.0).collect::<Vec<_>>(), [false, true, false]);
        assert_eq!(unnamed, [3, 6]);
        // -1 is every bit, of the 32 a parameter has at most.
        assert_eq!(bits(-1.0, &m).1, (3..32).collect::<Vec<_>>());
        assert!(bits(f64::INFINITY, &m).1.is_empty() && bits(f64::NAN, &m).1.is_empty());
        assert_eq!(super::ranges(&bits(-1.0, &m).1), "3–31");
        assert_eq!(super::ranges(&[3, 6, 7, 9, 10, 11]), "3, 6, 7, 9–11");
    }

    #[test]
    fn param_file() {
        let m = super::parse_param_file("# comment\nATC_RAT_RLL_P,0.135\nFOO 2\nBAR\t3 # x\n");
        assert_eq!(m["ATC_RAT_RLL_P"], 0.135);
        assert_eq!(m["FOO"], 2.0);
        assert_eq!(m["BAR"], 3.0);
        // QGroundControl's, in its save's layout.
        let m = super::parse_param_file(
            "# Onboard parameters for Vehicle 1\n#\n# Vehicle-Id Component-Id Name Value Type\n\
             1\t1\tACRO_BAL_PITCH\t1.000000000000000000\t9\n1\t1\tARMING_CHECK\t0\t6\n",
        );
        assert_eq!(m.len(), 2, "{m:?}");
        assert_eq!((m["ACRO_BAL_PITCH"], m["ARMING_CHECK"]), (1.0, 0.0));
        assert!(super::parse_param_file("not a\nparameter file\n1 2\n").is_empty());
    }

    /// With a release's descriptions saved, those are read, and the latest's (megabytes of
    /// XML) aren't, beside them; nothing is downloaded until asked.
    #[test]
    fn a_saved_release_s_descriptions_stand_alone() {
        let pdef = |doc: &str| {
            format!(
                r#"<paramfile><vehicles><parameters name="ArduSub">
                <param humanName="Frame" name="ArduSub:FRAME_CONFIG" documentation="{doc}"/>
                </parameters></vehicles></paramfile>"#
            )
        };
        let keys = docs_keys(VehicleType::Sub, Some("9.8.7"));
        for (k, doc) in keys.iter().zip(["the release's", "the latest's"]) {
            let p = meta_cache_path(k).expect("a cache folder in tests");
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, pdef(doc)).unwrap();
        }
        let ctx = egui::Context::default();
        let mut ps = super::ParamsState::default();
        let start = std::time::Instant::now();
        while !ps.meta.contains_key(&keys[0]) || ps.meta_load.is_some() {
            assert!(start.elapsed().as_secs() < 10, "the saved descriptions read");
            ps.ensure_meta(&keys, &ctx);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        for _ in 0..20 {
            ps.ensure_meta(&keys, &ctx);
        }
        assert_eq!(ps.meta.keys().collect::<Vec<_>>(), [&keys[0]], "only the release's");
        assert_eq!(ps.meta[&keys[0]]["FRAME_CONFIG"].doc, "the release's");
        assert!(ps.meta_load.is_none() && ps.meta_rx.is_none(), "nothing more read or downloaded");
    }

    #[test]
    fn parameter_documentation() {
        let xml = r#"<paramfile><vehicles><parameters name="Rover">
            <param humanName="Cruise speed" name="Rover:CRUISE_SPEED" documentation="Speed in auto modes">
                <field name="Range">0 100</field><field name="Units">m/s</field>
            </param>
            <param humanName="Pivot type" name="WP_PIVOT_TYPE" documentation="">
                <values><value code="0">Off</value><value code="1">On</value></values>
            </param>
            <param humanName="Log" name="LOG_BITMASK" documentation="">
                <bitmask><bit code="0">ATT</bit><bit code="1">GPS</bit></bitmask>
            </param>
            <param humanName="nameless"/>
        </parameters></vehicles></paramfile>"#;
        let m = super::parse_pdef(xml);
        assert_eq!(m.len(), 3, "a param without a name is skipped");
        let c = &m["CRUISE_SPEED"];
        assert_eq!((c.human.as_str(), c.units.as_str(), c.range.as_str()), ("Cruise speed", "m/s", "0 100"));
        assert_eq!(c.doc, "Speed in auto modes");
        assert_eq!(m["WP_PIVOT_TYPE"].values, [("0".to_string(), "Off".to_string()), ("1".into(), "On".into())]);
        assert_eq!(m["LOG_BITMASK"].bitmask[1], ("1".to_string(), "GPS".to_string()));
        assert!(super::parse_pdef("<not xml").is_empty());
    }
}
