//! Message/field tree. Click a field to add it to the active plot or take it off again, or
//! drag it onto any plot. Fields the active plot shows are marked in their series' colors,
//! and a strip at the bottom describes the message or field under the pointer.

use crate::state::{AppState, FieldDrag, LogId};
use egui::text::{LayoutJob, TextFormat};
use egui::{CollapsingHeader, Color32, RichText};
use std::collections::HashMap;

#[derive(Default)]
pub struct BrowserState {
    pub filter: String,
    /// Width that fits the current log's names, for that log.
    width: Option<(crate::state::LogKey, f32)>,
    /// The messages and fields the filter matches, per log and filter (fuzzy matching every
    /// field of every message each frame was the pane's main cost).
    listed: Option<(crate::state::LogKey, String, std::sync::Arc<Listed>)>,
    /// The custom series the filter matches, per definitions (generation) and filter.
    customs: Option<(u64, String, std::sync::Arc<Vec<crate::custom::CustomDef>>)>,
    /// Messages to open and close, once.
    pub fold: Option<Fold>,
    /// The same for those in Log format, which waits until that section is drawn.
    format_fold: Option<Fold>,
    /// Until when (egui's time) the first plotted message is kept in view, while the messages
    /// slide open and closed.
    reveal_until: Option<f64>,
}

/// What to do with the whole list of messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fold {
    /// Close them all.
    CollapseAll,
    /// Open those with a field on the active plot, and close the rest.
    OnlyPlotted,
}

impl Fold {
    /// Whether an item is opened, given whether the active plot shows any of it.
    fn open(self, plotted: bool) -> bool {
        self == Fold::OnlyPlotted && plotted
    }
}

/// Why Only plotted can't be used.
pub const NOTHING_PLOTTED: &str = "The active plot shows no fields of this log";

/// Messages (by name, in the log's order) with the indices of their fields to list.
type Listed = Vec<(String, Vec<usize>)>;

/// Records about the log itself, not the flight: how its messages are laid out, and the files
/// copied into it. They are listed last, in a section of their own.
const LOG_FORMAT: [&str; 5] = ["FMT", "FMTU", "UNIT", "MULT", "FILE"];

impl BrowserState {
    /// The pane width that shows the current log's message and field names in full, within
    /// limits (a fixed default without a log).
    pub fn content_width(&mut self, ui: &egui::Ui, st: &AppState) -> f32 {
        const DEFAULT: f32 = 240.0;
        let Some(l) = st.current_log() else { return DEFAULT };
        if let Some((k, w)) = self.width {
            if k == l.data_key() {
                return w;
            }
        }
        // The longest text, in monospace characters: a message header, or a field row
        // (name and unit), which sits one indent further in.
        let (mut head, mut row) = (0usize, 0usize);
        for t in l.log.messages.values() {
            head = head.max(t.name.chars().count() + 2);
            for (i, f) in t.fields.iter().enumerate() {
                if t.columns[i].is_num() {
                    let unit = f.unit.as_ref().map_or(0, |u| u.chars().count() + 4);
                    row = row.max(f.name.chars().count() + unit);
                }
            }
        }
        let font = egui::TextStyle::Monospace.resolve(ui.style());
        let ch = ui.fonts_mut(|f| f.glyph_width(&font, '0'));
        let sp = ui.spacing();
        let head_w = sp.icon_width + sp.icon_spacing + head as f32 * ch;
        let row_w = sp.indent + 2.0 * sp.button_padding.x + row as f32 * ch;
        // Pane margins and the scroll bar.
        let w = (head_w.max(row_w) + 2.0 * sp.item_spacing.x + sp.scroll.bar_width + 24.0).clamp(180.0, 420.0);
        self.width = Some((l.data_key(), w));
        w
    }
}

pub fn ui(ui: &mut egui::Ui, st: &mut AppState, bs: &mut BrowserState) {
    if st.logs.is_empty() {
        crate::util::empty_pane(ui, crate::util::NO_LOG);
        return;
    }
    ui.horizontal(|ui| {
        let w = ui.available_width() - ui.spacing().interact_size.y - ui.spacing().item_spacing.x;
        ui.add(egui::TextEdit::singleline(&mut bs.filter).hint_text("Filter (fuzzy, *, ?)").desired_width(w));
        let r = ui.button("+").on_hover_text("New custom series: a named expression (right-click: import, export)");
        if r.clicked() {
            crate::custom::open_editor(ui.ctx(), None, "");
        }
        r.context_menu(|ui| crate::custom::file_items(ui, st));
    });
    let li = st.current;
    let lid = st.logs[li].id;
    let log = st.logs[li].log.clone();
    let plotted = plotted_fields(st, lid, &log, ui.visuals().dark_mode);
    let filter = bs.filter.trim();
    ui.horizontal_wrapped(|ui| {
        const FILTERED: &str = "The filter opens every message it matches: clear it first";
        let r = ui
            .add_enabled(filter.is_empty(), egui::Button::new("Collapse all").small())
            .on_hover_text("Close every message")
            .on_disabled_hover_text(FILTERED);
        if r.clicked() {
            bs.fold = Some(Fold::CollapseAll);
        }
        let any = !plotted.is_empty();
        let r = ui
            .add_enabled(filter.is_empty() && any, egui::Button::new("Only plotted").small())
            .on_hover_text("Open the messages with a field on the active plot (marked ●), and close the rest")
            .on_disabled_hover_text(if any { FILTERED } else { NOTHING_PLOTTED });
        if r.clicked() {
            bs.fold = Some(Fold::OnlyPlotted);
        }
        ui.checkbox(&mut st.settings.field_descriptions, "Descriptions").on_hover_text(
            "Show what each message holds beside its name. Pointing at a message shows it below the list either way.",
        );
    });
    ui.separator();
    let now = ui.input(|i| i.time);
    let fold = bs.fold.take();
    if let Some(f) = fold {
        bs.format_fold = fold;
        bs.reveal_until = (f == Fold::OnlyPlotted).then(|| now + ui.style().animation_time as f64 + 0.05);
    }
    let mut reveal = bs.reveal_until.is_some_and(|t| now <= t);
    if !reveal {
        bs.reveal_until = None;
    }
    let mono = egui::TextStyle::Monospace.resolve(ui.style());
    let text_col = ui.visuals().text_color();
    let strong_col = ui.visuals().strong_text_color();
    let weak_col = ui.visuals().weak_text_color();
    let small = egui::TextStyle::Small.resolve(ui.style());
    // A name, after a dot in each series' color when the active plot shows it.
    let marked = |name: &str, colors: &[Color32]| {
        let mut job = LayoutJob::default();
        for &c in colors {
            job.append("● ", 0.0, TextFormat::simple(mono.clone(), c));
        }
        let col = if colors.is_empty() { text_col } else { strong_col };
        job.append(name, 0.0, TextFormat::simple(mono.clone(), col));
        job
    };
    // The bottom strip: room for a heading, two lines of description and a hint.
    let row_h = ui.text_style_height(&egui::TextStyle::Body);
    let strip_h = 4.0 * row_h + 2.0 * ui.spacing().item_spacing.y + 8.0;
    let mut toggled: Option<String> = None;
    // A message header's menu: (message, what to do).
    let mut msg_action: Option<(String, MsgAction)> = None;
    let mut show_field: Option<(String, String)> = None;
    let has_view = st.shared.view_x.is_some();
    // What the strip describes: (message, field; empty for a message).
    let mut hovered: Option<(String, String)> = None;
    let mut hovered_custom: Option<crate::custom::CustomDef> = None;
    let generation = crate::custom::generation();
    if !bs.customs.as_ref().is_some_and(|(g, f, _)| *g == generation && f == filter) {
        let fuzzy = crate::util::Fuzzy::new(filter);
        let list = crate::custom::all()
            .into_iter()
            .filter(|d| fuzzy.is_empty() || fuzzy.matches(&d.name) || fuzzy.matches(&d.expr))
            .collect();
        bs.customs = Some((generation, filter.to_string(), std::sync::Arc::new(list)));
    }
    let customs = bs.customs.as_ref().map(|c| c.2.clone()).unwrap_or_default();
    let key = st.logs[li].data_key();
    if !bs.listed.as_ref().is_some_and(|(k, f, _)| *k == key && f == filter) {
        let fuzzy = crate::util::Fuzzy::new(filter);
        let mut full = String::new();
        let mut list = Vec::new();
        for t in log.messages.values() {
            let msg_match = fuzzy.is_empty() || fuzzy.matches(&t.name);
            let fields: Vec<usize> = (0..t.fields.len())
                .filter(|&i| t.columns[i].is_num())
                .filter(|&i| {
                    msg_match || {
                        full.clear();
                        full.push_str(&t.name);
                        full.push('.');
                        full.push_str(&t.fields[i].name);
                        // A servo output also matches by what it drives ("motor1").
                        fuzzy.matches(&full)
                            || crate::diagnostics::servo_field_function(&log, &t.name, &t.fields[i].name)
                                .is_some_and(|f| fuzzy.matches(&f))
                    }
                })
                .collect();
            // A message with only text or array fields (VER, FILE) is still listed when
            // its name matches: its rows can be shown and exported.
            if fields.is_empty() && !(msg_match && !t.is_empty()) {
                continue;
            }
            list.push((t.name.clone(), fields));
        }
        bs.listed = Some((key, filter.to_string(), std::sync::Arc::new(list)));
    }
    let listed = bs.listed.as_ref().map(|l| l.2.clone()).unwrap_or_default();
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .max_height((ui.available_height() - strip_h).max(row_h * 3.0))
        .show(ui, |ui| {
            if !customs.is_empty() {
                let header = CollapsingHeader::new(RichText::new("Custom").strong())
                    .id_salt("custom-series")
                    .default_open(true)
                    .open(if filter.is_empty() {
                        fold.map(|f| f.open(!plotted.customs.is_empty()))
                    } else {
                        Some(true)
                    })
                    .show(ui, |ui| {
                        for d in customs.iter() {
                            let colors = plotted.customs.get(&d.name).map_or(&[][..], |v| v);
                            let r = ui.add(
                                egui::Button::selectable(false, marked(&d.name, colors))
                                    .sense(egui::Sense::click_and_drag()),
                            );
                            r.dnd_set_drag_payload(FieldDrag { log: lid, expr: d.name.clone() });
                            if r.dragged() {
                                drag_label(ui.ctx(), &d.name);
                            }
                            if r.clicked() {
                                toggled = Some(d.name.clone());
                            }
                            if r.clicked() || r.drag_started() {
                                crate::util::learn(ui.ctx(), "fields");
                            }
                            if r.hovered() {
                                hovered_custom = Some(d.clone());
                            }
                            r.context_menu(|ui| {
                                if ui.button("Edit…").clicked() {
                                    crate::custom::open_editor(ui.ctx(), Some(&d.name), "");
                                    ui.close();
                                }
                            });
                        }
                    });
                header.header_response.context_menu(|ui| crate::custom::file_items(ui, st));
            }
            let mut message = |ui: &mut egui::Ui, name: &str, fields: &[usize], fold: Option<Fold>| {
                let Some(t) = log.messages.get(name) else { return };
                let mut header = marked(&t.name, &[]);
                for &c in plotted.messages.get(&t.name).map_or(&[][..], |v| v) {
                    header.append(" ●", 0.0, TextFormat::simple(mono.clone(), c));
                }
                // What it holds, when asked for, as far as the pane is wide; always in full in the
                // strip below. Screen readers get it apart from the name.
                let label = header.text.clone();
                let is_plotted = plotted.messages.contains_key(&t.name);
                let about = st.log_enums.doc(&log, &t.name, "").map(|d| sentence(&d.text)).unwrap_or_default();
                if st.settings.field_descriptions && !about.is_empty() {
                    header.append(&about, 8.0, TextFormat::simple(small.clone(), weak_col));
                }
                let resp = CollapsingHeader::new(header)
                    .wrap_mode(egui::TextWrapMode::Truncate)
                    .id_salt((lid, &t.name))
                    .open(if filter.is_empty() { fold.map(|f| f.open(is_plotted)) } else { Some(true) })
                    .show(ui, |ui| {
                        let rate = crate::util::rate_hz(&t.time).map_or(String::new(), |r| format!(" · {r:.1} Hz"));
                        ui.label(RichText::new(format!("{} rows{rate}", t.len())).small().weak());
                        if fields.is_empty() {
                            ui.label(RichText::new("No plottable fields: right-click for its rows").small().weak());
                        }
                        for &i in fields {
                            let f = &t.fields[i];
                            let expr = format!("{}.{}", t.name, f.name);
                            // RCOU.C1 (Motor1): what a servo output drives, from SERVOn_FUNCTION.
                            let name = match crate::diagnostics::servo_field_function(&log, &t.name, &f.name) {
                                Some(func) => format!("{} ({func})", f.name),
                                None => f.name.clone(),
                            };
                            let label = match &f.unit {
                                Some(u) => format!("{name}  [{u}]"),
                                None => name,
                            };
                            let colors = plotted.fields.get(&(t.name.clone(), f.name.clone())).map_or(&[][..], |v| v);
                            // One widget senses clicks and drags: egui's drag source lays a
                            // drag-only area over its contents, which swallows their clicks.
                            let r = ui.add(
                                egui::Button::selectable(false, marked(&label, colors))
                                    .sense(egui::Sense::click_and_drag()),
                            );
                            r.dnd_set_drag_payload(FieldDrag { log: lid, expr: expr.clone() });
                            if r.dragged() {
                                drag_label(ui.ctx(), &expr);
                            }
                            if r.clicked() {
                                toggled = Some(expr.clone());
                            }
                            if r.clicked() || r.drag_started() {
                                crate::util::learn(ui.ctx(), "fields");
                            }
                            if r.hovered() {
                                hovered = Some((t.name.clone(), f.name.clone()));
                            }
                            r.context_menu(|ui| {
                                if ui.button("Show rows").clicked() {
                                    show_field = Some((t.name.clone(), f.name.clone()));
                                    ui.close();
                                }
                            });
                        }
                    });
                if reveal && is_plotted {
                    resp.header_response.scroll_to_me(Some(egui::Align::Min));
                    reveal = false;
                }
                ui.ctx().accesskit_node_builder(resp.header_response.id, |node| {
                    node.set_label(label);
                    if !about.is_empty() {
                        node.set_description(about);
                    }
                });
                if resp.header_response.hovered() {
                    hovered = Some((t.name.clone(), String::new()));
                }
                resp.header_response.context_menu(|ui| {
                    for (label, a) in [
                        ("Show rows", MsgAction::Show),
                        ("Export CSV, whole log…", MsgAction::Export(false)),
                        ("Export CSV, plots' range…", MsgAction::Export(true)),
                    ] {
                        let enabled = has_view || !matches!(a, MsgAction::Export(true));
                        if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
                            msg_action = Some((t.name.clone(), a));
                            ui.close();
                        }
                    }
                });
            };
            let (format, flight): (Vec<_>, Vec<_>) =
                listed.iter().partition(|(name, _)| LOG_FORMAT.contains(&name.as_str()));
            for (name, fields) in flight {
                message(ui, name, fields, fold);
            }
            if !format.is_empty() {
                let any = format.iter().any(|(name, _)| plotted.messages.contains_key(name));
                CollapsingHeader::new(RichText::new("Log format").weak())
                    .id_salt("log-format")
                    .open(if filter.is_empty() { fold.map(|f| f.open(any)) } else { Some(true) })
                    .show(ui, |ui| {
                        // A filter holds them open: it waits until that is cleared.
                        let fold = if filter.is_empty() { bs.format_fold.take() } else { None };
                        for (name, fields) in format {
                            message(ui, name, fields, fold);
                        }
                    });
            }
        });
    // STRAKE_FIELD (MSG.Field) stands in for the pointer, for screenshot runs.
    let shown = hovered.or_else(|| {
        let e = std::env::var("STRAKE_FIELD").ok()?;
        let (m, f) = e.rsplit_once('.')?;
        Some((m.to_string(), f.to_string()))
    });
    ui.separator();
    match hovered_custom {
        Some(d) => describe_custom(ui, st, lid, &d),
        None => describe(ui, st, &log, shown),
    }
    if let Some(e) = toggled {
        st.toggle_request = Some(st.spec(lid, &e, false));
    }
    if let Some((m, f)) = show_field {
        st.rows.msg = m;
        st.rows.field = Some(f);
        st.show_pane = Some("Rows");
    }
    match msg_action {
        Some((m, MsgAction::Show)) => {
            st.rows.msg = m;
            st.rows.field = None;
            st.show_pane = Some("Rows");
        }
        Some((m, MsgAction::Export(range))) => export_message(st, &log, &m, range),
        None => {}
    }
}

#[derive(Clone, Copy)]
enum MsgAction {
    Show,
    /// As CSV: true for the plots' time range only.
    Export(bool),
}

/// Every field of message `msg` as CSV, for the whole log or the plots' time range.
fn export_message(st: &mut AppState, log: &std::sync::Arc<logcore::Log>, msg: &str, range: bool) {
    let Some(t) = log.table(msg) else { return };
    let offset = st.current_log().map_or(0.0, |l| l.offset());
    let rows: Vec<usize> = match st.shared.view_x.filter(|_| range) {
        Some((a, b)) => {
            let (a, b) = (a - offset, b - offset);
            let i0 = t.time.partition_point(|x| x.total_cmp(&a).is_lt());
            let i1 = t.time.partition_point(|&x| logcore::at_or_before(x, b));
            (i0..i1.max(i0)).collect()
        }
        None => (0..t.len()).collect(),
    };
    if let Some(out) = crate::plot_export::save_dialog(&crate::rows::csv_name(st, msg), "CSV", "csv") {
        let (log, msg) = (log.clone(), msg.to_string());
        st.spawn_job(move || crate::rows::write_csv(&log, &msg, None, &rows, offset, &out));
    }
}

/// What the active plot shows from one log: each field's series colors, and each message's
/// (every series using one of its fields), in the plot's series order so the dots hold still.
#[derive(Default)]
struct Plotted {
    fields: HashMap<(String, String), Vec<Color32>>,
    messages: HashMap<String, Vec<Color32>>,
    /// Custom series by name.
    customs: HashMap<String, Vec<Color32>>,
}

impl Plotted {
    fn is_empty(&self) -> bool {
        self.messages.is_empty() && self.customs.is_empty()
    }
}

/// Whether the active plot shows anything listed in Fields.
pub fn any_plotted(st: &AppState) -> bool {
    st.current_log().is_some_and(|l| !plotted_fields(st, l.id, &l.log, true).is_empty())
}

/// The strip under the tree for a custom series: its definition, and whether it works on
/// the log shown.
fn describe_custom(ui: &mut egui::Ui, st: &AppState, lid: LogId, d: &crate::custom::CustomDef) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(&d.name).monospace().strong());
        ui.label(RichText::new(format!("= {}", d.expr)).monospace());
    });
    if let Some(u) = &d.unit {
        ui.label(RichText::new(u).monospace().weak());
    }
    // Whether this log has what it uses, read off the definition: pointing at it doesn't
    // evaluate it (that can take a while), clicking or dragging it does.
    // (worked out once per definitions and log, not every frame of the hover; one entry per
    // series and log, replaced when they change, so a live log's updates don't pile them up)
    let id = egui::Id::unique(("custom-missing", &d.name, lid));
    let key = (crate::custom::generation(), st.log(lid).map(|l| l.data_key()));
    type Memo = ((u64, Option<crate::state::LogKey>), Option<String>);
    let missing = match ui.data(|m| m.get_temp::<Memo>(id)) {
        Some((k, r)) if k == key => r,
        _ => {
            let r = custom_missing(st, lid, d);
            ui.data_mut(|m| m.insert_temp::<Memo>(id, (key, r.clone())));
            r
        }
    };
    if let Some(why) = missing {
        ui.label(RichText::new(format!("Not in this log: {why}")).weak());
    }
    ui.label(
        RichText::new(
            "A custom series: click or drag it like a field, use its name in expressions, right-click to edit.",
        )
        .small()
        .weak(),
    );
}

/// What log `lid` lacks for custom series `d`, if anything.
fn custom_missing(st: &AppState, lid: LogId, d: &crate::custom::CustomDef) -> Option<String> {
    match crate::custom::parse(&d.name) {
        Err(e) => Some(e.to_string()),
        Ok(e) => st.log(lid).and_then(|l| {
            let gone: Vec<String> = e
                .fields()
                .into_iter()
                .filter(|(m, f)| !l.log.table(m).is_some_and(|t| t.field_index(f).is_some()))
                .map(|(m, f)| format!("{m}.{f}"))
                .collect();
            (!gone.is_empty()).then(|| format!("this log has no {}", gone.join(", ")))
        }),
    }
}

/// The field being dragged, drawn at the pointer.
fn drag_label(ctx: &egui::Context, expr: &str) {
    ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
    let Some(p) = ctx.pointer_interact_pos() else { return };
    egui::Area::new(egui::Id::unique("field-drag-label"))
        .order(egui::Order::Tooltip)
        .fixed_pos(p + egui::vec2(12.0, 4.0))
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.label(RichText::new(expr).monospace());
            });
        });
}

/// Fields the active plot shows from log `lid`, with the colors of the series using them
/// (an expression such as `ATT.DesRoll - ATT.Roll` uses two).
fn plotted_fields(st: &AppState, lid: LogId, log: &logcore::Log, dark: bool) -> Plotted {
    let mut out = Plotted::default();
    let Some(sources) = st.shared.active_plot.and_then(|id| st.plot_sources.get(&id)) else { return out };
    let push = |v: &mut Vec<Color32>, c: Color32| {
        if !v.contains(&c) {
            v.push(c);
        }
    };
    let mut defs: Option<Vec<crate::custom::CustomDef>> = None;
    for s in sources.iter().filter(|s| s.log == lid) {
        let c = crate::util::series_color(s.color, dark);
        // Custom series named, and those they use in turn.
        if expr::parse(&s.expr).is_ok_and(|e| !e.names().is_empty()) {
            let defs = defs.get_or_insert_with(crate::custom::all);
            for n in crate::custom::names_used(&s.expr, defs) {
                push(out.customs.entry(n).or_default(), c);
            }
        }
        let Ok(e) = crate::custom::parse(&s.expr) else { continue };
        for (m, f) in e.fields() {
            let Some(t) = log.table(&m) else { continue };
            let Some(i) = t.field_index(&f) else { continue };
            push(out.fields.entry((t.name.clone(), t.fields[i].name.clone())).or_default(), c);
            push(out.messages.entry(t.name.clone()).or_default(), c);
        }
    }
    out
}

/// The strip under the tree: what the log metadata says about a message or field.
fn describe(ui: &mut egui::Ui, st: &AppState, log: &std::sync::Arc<logcore::Log>, item: Option<(String, String)>) {
    let Some((msg, field)) = item else {
        // Until a field has been plotted once; the strip then waits for something to describe.
        crate::util::hint(
            ui,
            "fields",
            "Point at a message or field to see what it holds. Click a field to add it to the active plot or \
             take it off again, or drag it onto any plot.",
        );
        return;
    };
    let doc = st.log_enums.doc(log, &msg, &field);
    let table = log.table(&msg);
    let log_unit = table
        .and_then(|t| t.field_index(&field).filter(|_| !field.is_empty()).map(|i| (t, i)))
        .and_then(|(t, i)| t.fields[i].unit.clone());
    let units = log_unit.or_else(|| doc.as_ref().map(|d| d.units.clone()).filter(|u| !u.is_empty()));
    ui.horizontal_wrapped(|ui| {
        let name = if field.is_empty() { msg.clone() } else { format!("{msg}.{field}") };
        ui.label(RichText::new(name).monospace().strong());
        if let Some(u) = units {
            ui.label(RichText::new(u).monospace().weak());
        }
        if let Some(func) = crate::diagnostics::servo_field_function(log, &msg, &field) {
            ui.label(RichText::new(format!("drives {func}, as its SERVOn_FUNCTION is set")).small().weak());
        }
        if field.is_empty() {
            if let Some(t) = table {
                ui.label(RichText::new(format!("{} fields", t.fields.len())).small().weak());
            }
        }
    });
    match doc.filter(|d| !d.text.is_empty()) {
        Some(d) => {
            ui.label(sentence(&d.text));
        }
        None => {
            ui.label(RichText::new("No description in the log metadata.").weak());
        }
    }
    if !field.is_empty() {
        crate::util::hint(
            ui,
            "fields",
            "Click to add it to the active plot or take it off again, or drag it onto any plot.",
        );
    }
}

/// Metadata descriptions start lowercase ("achieved vehicle roll"): capitalized to read as
/// a sentence.
fn sentence(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// The log the panes show (Fields, Map, 3D view, Parameters, Events & messages, Info and
/// the tuning tools), in the menu bar for all of them: a menu when several are open.
pub fn log_picker(ui: &mut egui::Ui, st: &mut AppState) {
    let Some(cur) = st.logs.get(st.current) else { return };
    ui.label(RichText::new("Log").weak());
    let path = |l: &crate::state::LoadedLog| l.log.path.as_ref().map_or(l.name.clone(), |p| p.display().to_string());
    if st.logs.len() == 1 {
        ui.label(RichText::new(&cur.name).weak()).on_hover_text(path(cur));
        return;
    }
    let name = |i: usize, l: &crate::state::LoadedLog| format!("#{} {}", i + 1, l.name);
    let r = egui::ComboBox::from_id_salt("log-select")
        .selected_text(name(st.current, cur))
        .truncate()
        .width(ui.available_width().min(320.0))
        .show_ui(ui, |ui| {
            for (i, l) in st.logs.iter().enumerate() {
                ui.selectable_value(&mut st.current, i, name(i, l)).on_hover_text(path(l));
            }
        });
    r.response.on_hover_text(format!(
        "The log shown by Fields, Map, 3D view, HUD, Rows, Parameters, Events & messages, Info and the tuning tools \
         ({} logs open). Plots keep their own series so several logs can be overlaid.",
        st.logs.len()
    ));
}
