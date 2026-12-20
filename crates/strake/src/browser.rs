//! Message/field tree. Click a field to add it to the active plot, or drag it onto any plot.

use crate::state::{AppState, FieldDrag};
use egui::{CollapsingHeader, RichText};

#[derive(Default)]
pub struct BrowserState {
    pub filter: String,
    /// Width that fits the current log's names, for that log.
    width: Option<(crate::state::LogKey, f32)>,
}

impl BrowserState {
    /// The pane width that shows the current log's message and field names in full, within
    /// limits (a fixed default without a log).
    pub fn content_width(&mut self, ui: &egui::Ui, st: &AppState) -> f32 {
        const DEFAULT: f32 = 240.0;
        let Some(l) = st.current_log() else { return DEFAULT };
        if let Some((k, w)) = self.width {
            if k == l.key() {
                return w;
            }
        }
        // The longest text, in monospace characters: a message header, or a field row
        // (name and unit), which sits one indent further in.
        let (mut head, mut row) = (0usize, 0usize);
        for t in l.log.messages.values() {
            head = head.max(t.name.chars().count() + 2);
            for (i, f) in t.fields.iter().enumerate() {
                if t.columns[i].as_num().is_some() {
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
        self.width = Some((l.key(), w));
        w
    }
}

pub fn ui(ui: &mut egui::Ui, st: &mut AppState, bs: &mut BrowserState) {
    if st.logs.is_empty() {
        ui.label("No log loaded");
        return;
    }
    log_selector(ui, st);
    ui.add(
        egui::TextEdit::singleline(&mut bs.filter)
            .hint_text("Filter (e.g. att.roll, vibe)")
            .desired_width(f32::INFINITY),
    );
    ui.separator();

    let li = st.current;
    let lid = st.logs[li].id;
    let log = st.logs[li].log.clone();
    let filter = bs.filter.to_ascii_lowercase();
    let mut clicked: Vec<String> = Vec::new();
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        for t in log.messages.values() {
            let msg_match = filter.is_empty() || t.name.to_ascii_lowercase().contains(&filter);
            let fields: Vec<usize> = (0..t.fields.len())
                .filter(|&i| t.columns[i].as_num().is_some())
                .filter(|&i| {
                    msg_match || format!("{}.{}", t.name, t.fields[i].name).to_ascii_lowercase().contains(&filter)
                })
                .collect();
            if fields.is_empty() {
                continue;
            }
            let rate =
                if t.len() > 1 { (t.len() - 1) as f64 / (t.time[t.len() - 1] - t.time[0]).max(1e-6) } else { 0.0 };
            let header = format!("{}  ", t.name);
            CollapsingHeader::new(RichText::new(header).monospace())
                .id_salt((lid, &t.name))
                .open(if filter.is_empty() { None } else { Some(true) })
                .show(ui, |ui| {
                    ui.label(RichText::new(format!("{} rows · {:.1} Hz", t.len(), rate)).small().weak());
                    for i in fields {
                        let f = &t.fields[i];
                        let expr = format!("{}.{}", t.name, f.name);
                        let label = match &f.unit {
                            Some(u) => format!("{}  [{u}]", f.name),
                            None => f.name.clone(),
                        };
                        let id = egui::Id::unique(("field", lid, &expr));
                        let r = ui.dnd_drag_source(id, FieldDrag { log: lid, expr: expr.clone() }, |ui| {
                            ui.add(egui::Button::selectable(false, RichText::new(label).monospace()))
                        });
                        if r.inner.clicked() {
                            clicked.push(expr.clone());
                        }
                        r.inner.on_hover_text(format!("{expr}\nclick: add to active plot · drag: drop onto a plot"));
                    }
                });
        }
    });
    for e in clicked {
        let s = st.spec(lid, &e, false);
        st.add_requests.push(s);
    }
}

pub fn log_selector(ui: &mut egui::Ui, st: &mut AppState) {
    if st.logs.len() > 1 {
        let cur = st.logs.get(st.current).map(|l| l.name.clone()).unwrap_or_default();
        egui::ComboBox::from_id_salt("log-select")
            .selected_text(format!("#{} {}", st.current + 1, cur))
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                for (i, l) in st.logs.iter().enumerate() {
                    ui.selectable_value(&mut st.current, i, format!("#{} {}", i + 1, l.name));
                }
            });
    }
}
