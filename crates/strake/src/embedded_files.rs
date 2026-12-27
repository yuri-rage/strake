//! Files embedded in a log (`FILE` records), in the Info pane: each copy logged, with
//! when, its size and any bytes lost; a text file can be read in place, and any saved.

use crate::state::AppState;
use crate::util::fmt_time;
use dataflash::{EmbeddedFile, FileCopy};
use egui::RichText;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// What a file ArduPilot logs on arming holds, by its name as logged.
fn about(name: &str) -> Option<&'static str> {
    Some(match name {
        "@SYS/uarts.txt" => "Serial ports: each port's driver, bytes sent and received, and rates",
        "@SYS/threads.txt" => "Threads: each one's priority and free stack",
        "@SYS/memory.txt" => "Memory: free memory in each region of the board's RAM",
        "@SYS/timers.txt" => "Timers: the board's hardware timers and what uses them",
        "@SYS/dma.txt" => "DMA: how the board's DMA channels are shared and how busy they are",
        "@ROMFS/hwdef.dat" | "hwdef.dat" => "The board's hardware definition (hwdef), as built into the firmware",
        "@SYS/storage.bin" => {
            "The board's storage, raw: parameters, missions, fences and rally points as the board keeps them"
        }
        "@SYS/crash_dump.bin" | "crash_dump.bin" | "CrashDump.DAT" => {
            "A crash dump the board saved after a crash (a watchdog reset or a fault), for ArduPilot's developers"
        }
        "defaults.parm" => "The default parameters built into this firmware for the board",
        _ if name.ends_with(".lua") => "A Lua script, logged when scripting loaded it",
        _ => return None,
    })
}

/// A name to save `file` under: its name without the folder, with anything a file name
/// can't hold replaced, and `copy` (1 and up) added when the file was logged with more
/// than one content.
pub fn file_name(file: &EmbeddedFile, copy: usize) -> String {
    let base = file.name.rsplit('/').next().unwrap_or_default();
    let mut name: String =
        base.chars().map(|c| if c.is_control() || r#"\/:*?"<>|"#.contains(c) { '_' } else { c }).collect();
    // (Windows drops a trailing dot or space, which a name cut at 16 bytes can end in)
    name.truncate(name.trim_end_matches(['.', ' ']).len());
    if name.trim_start_matches(['.', ' ']).is_empty() {
        name = "file".into();
    }
    if file.copies.len() > 1 {
        name = match name.rsplit_once('.') {
            Some((stem, ext)) if !stem.is_empty() => format!("{stem}-{copy}.{ext}"),
            _ => format!("{name}-{copy}"),
        };
    }
    name
}

/// `dir/name`, or with a number added (`uarts (2).txt`) if that's taken: saving a log's
/// files into a folder never replaces a file there.
fn free_path(dir: &Path, name: &str) -> PathBuf {
    let free = |p: &Path| p.symlink_metadata().is_err();
    let p = dir.join(name);
    if free(&p) {
        return p;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    (2..).map(|n| dir.join(format!("{stem} ({n}){ext}"))).find(|p| free(p)).expect("a free name")
}

/// Write every copy of every file into `dir`; how many were written.
pub fn save_all_to(files: &[EmbeddedFile], dir: &Path) -> std::io::Result<usize> {
    let mut n = 0;
    for f in files {
        for (k, c) in f.copies.iter().enumerate() {
            crate::util::write_atomic(&free_path(dir, &file_name(f, k + 1)), &c.data)?;
            n += 1;
        }
    }
    Ok(n)
}

/// The current log's files.
fn current_files(st: &AppState) -> Vec<EmbeddedFile> {
    st.logs.get(st.current).map(|l| dataflash::embedded_files(&l.log)).unwrap_or_default()
}

/// Ask for a folder and save every file in the current log there.
pub fn save_all_dialog(st: &mut AppState) {
    save_all(st, &current_files(st));
}

fn save_all(st: &mut AppState, files: &[EmbeddedFile]) {
    if files.is_empty() {
        st.notices.push(("This log holds no files".into(), false));
        return;
    }
    let Some(dir) = crate::dialogs::dialog(crate::dialogs::Dir::Save)
        .set_title("Folder to save the log's files in")
        .pick_folder()
        .inspect(|p| crate::dialogs::used(crate::dialogs::Dir::Save, p))
    else {
        return;
    };
    match save_all_to(files, &dir) {
        Ok(n) => {
            st.notices.push((format!("Saved {n} file{} to {}", if n == 1 { "" } else { "s" }, dir.display()), false))
        }
        Err(e) => st.notices.push((format!("Couldn't save the log's files: {e}"), true)),
    }
}

fn save_one(st: &mut AppState, file: &EmbeddedFile, copy: usize) {
    let Some(c) = file.copies.get(copy) else { return };
    let Some(p) = crate::dialogs::dialog(crate::dialogs::Dir::Save)
        .set_file_name(file_name(file, copy + 1))
        .save_file()
        .inspect(|p| crate::dialogs::used(crate::dialogs::Dir::Save, p))
    else {
        return;
    };
    match crate::util::write_atomic(&p, &c.data) {
        Ok(()) => st.notices.push((format!("Saved {}", p.display()), false)),
        Err(e) => st.notices.push((format!("Couldn't save {}: {e}", p.display()), true)),
    }
}

/// "790 B", "16.0 KiB".
fn fmt_size(n: usize) -> String {
    if n < 1024 {
        format!("{n} B")
    } else {
        format!("{:.1} KiB", n as f64 / 1024.0)
    }
}

/// "64 B missing", for a copy with lost records.
fn missing_note(c: &FileCopy) -> Option<String> {
    let n: usize = c.missing.iter().map(|m| m.1).sum();
    (n > 0).then(|| format!("{} missing", fmt_size(n)))
}

/// How the viewer shows a byte that no record holds.
const MISSING: char = '░';
/// How the viewer shows bytes that aren't UTF-8 text (the fonts have no `U+FFFD`).
const NOT_TEXT: char = '▒';

/// A text copy as the viewer shows it: missing bytes as [`MISSING`]; bytes that aren't
/// UTF-8, and control bytes other than line breaks and tabs, as [`NOT_TEXT`].
fn view_text(c: &FileCopy) -> String {
    let text = |b: &[u8]| {
        String::from_utf8_lossy(b)
            .chars()
            .map(|c| match c {
                '\n' | '\r' | '\t' => c,
                char::REPLACEMENT_CHARACTER => NOT_TEXT,
                c if c.is_control() => NOT_TEXT,
                c => c,
            })
            .collect::<String>()
    };
    let mut out = String::with_capacity(c.data.len());
    let mut at = 0;
    for &(o, n) in &c.missing {
        out.push_str(&text(&c.data[at.min(o)..o]));
        out.extend(std::iter::repeat_n(MISSING, n));
        at = o + n;
    }
    out.push_str(&text(&c.data[at.min(c.data.len())..]));
    out
}

/// The file being read, as the viewer shows it.
#[derive(Clone)]
struct Viewing {
    title: String,
    text: Arc<String>,
    note: Option<String>,
}

const VIEW_ID: &str = "embedded-file-view";

/// The Files part of the Info pane, for `files` (the current log's).
pub fn ui(ui: &mut egui::Ui, st: &mut AppState, files: &[EmbeddedFile]) {
    let mut jump_to = None;
    let mut save: Option<(usize, usize)> = None;
    let mut view: Option<Viewing> = None;
    let mut all = false;
    // One line per copy, in slots as wide as their widest entry, so the columns line up
    // when there's room. In a narrow pane the line wraps: the buttons, then the times (as
    // many as the file was logged), go to the next line instead of past the edge.
    // Wrap at the pane's visible edge: the Info pane's content can be wider than the pane
    // (a long file path), and is clipped there.
    let visible = (ui.clip_rect().right() - ui.cursor().left()).max(120.0);
    ui.set_max_width(visible.min(ui.available_width()));
    let mono = egui::TextStyle::Monospace.resolve(ui.style());
    let body = egui::TextStyle::Body.resolve(ui.style());
    let gap = ui.spacing().item_spacing.x;
    let width = |s: &str, font: &egui::FontId| {
        ui.painter().layout_no_wrap(s.to_string(), font.clone(), egui::Color32::WHITE).size().x
    };
    let shown_name = |f: &EmbeddedFile| if f.name_may_be_cut() { format!("{}…", f.name) } else { f.name.clone() };
    let copy_label = |f: &EmbeddedFile, ci: usize| format!("copy {} of {}", ci + 1, f.copies.len());
    let name_w = files
        .iter()
        .flat_map(|f| {
            let copies = (1..f.copies.len()).map(|ci| width(&copy_label(f, ci), &body));
            std::iter::once(width(&shown_name(f), &mono)).chain(copies)
        })
        .fold(0.0, f32::max);
    let size_w = files
        .iter()
        .flat_map(|f| &f.copies)
        .map(|c| width(&fmt_size(c.data.len()), &body) + missing_note(c).map_or(0.0, |m| gap + width(&m, &body)))
        .fold(0.0, f32::max);
    let button = |s: &str| width(s, &body) + 2.0 * ui.spacing().button_padding.x;
    let buttons_w = button("View") + gap + button("Save…");
    let row_h = ui.spacing().interact_size.y;
    let slot = |ui: &mut egui::Ui, w: f32, add: &mut dyn FnMut(&mut egui::Ui)| {
        ui.allocate_ui_with_layout(egui::vec2(w, row_h), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_width(w);
            add(ui)
        });
    };
    for (fi, f) in files.iter().enumerate() {
        for (ci, c) in f.copies.iter().enumerate() {
            ui.horizontal_wrapped(|ui| {
                slot(ui, name_w, &mut |ui| {
                    if ci > 0 {
                        ui.label(RichText::new(copy_label(f, ci)).weak())
                            .on_hover_text("Logged again with other contents: each copy is kept");
                        return;
                    }
                    let cut = f.name_may_be_cut();
                    let tip: Vec<&str> = about(&f.name)
                        .into_iter()
                        .chain(cut.then_some(
                            "The name fills the 16 characters ArduPilot logs, so its end may be cut off, \
                             extension included. The rest of the name isn't in the log.",
                        ))
                        .collect();
                    let r = ui.label(RichText::new(shown_name(f)).monospace());
                    if !tip.is_empty() {
                        r.on_hover_text(tip.join("\n\n"));
                    }
                });
                slot(ui, size_w, &mut |ui| {
                    ui.label(fmt_size(c.data.len()));
                    if let Some(m) = missing_note(c) {
                        ui.colored_label(ui.visuals().warn_fg_color, m).on_hover_text(
                            "Records of this copy are not in the log (a damaged log): those bytes are zeros \
                             in the saved file",
                        );
                    }
                });
                slot(ui, buttons_w, &mut |ui| {
                    // Save… first: every row has it, so it stays in one place.
                    if ui.small_button("Save…").on_hover_text("Save this file").clicked() {
                        save = Some((fi, ci));
                    }
                    if c.is_text() && ui.small_button("View").on_hover_text("Read the file here").clicked() {
                        let copy = if f.copies.len() > 1 { format!(" (copy {})", ci + 1) } else { String::new() };
                        view = Some(Viewing {
                            title: format!("{}{copy}", f.name),
                            text: Arc::new(view_text(c)),
                            note: missing_note(c).map(|m| format!("{m}: each missing byte is shown as {MISSING}")),
                        });
                    }
                });
                for &t in &c.logged {
                    if ui
                        .small_button(fmt_time(t))
                        .on_hover_text("Logged at this moment: click to jump there")
                        .clicked()
                    {
                        jump_to = Some(t);
                    }
                }
            });
        }
    }
    ui.add_space(4.0);
    if ui.button("Save all…").on_hover_text("Save every file into a folder").clicked() {
        all = true;
    }
    if let Some(t) = jump_to {
        st.shared.center_on(st.to_timeline(t));
    }
    if let Some((fi, ci)) = save {
        save_one(st, &files[fi], ci);
    }
    if all {
        save_all(st, files);
    }
    let id = egui::Id::unique(VIEW_ID);
    if let Some(v) = view {
        ui.data_mut(|d| d.insert_temp(id, Some(v)));
    }
    let Some(v) = ui.data(|d| d.get_temp::<Option<Viewing>>(id)).flatten() else { return };
    let close = crate::dialog::modal(ui.ctx(), VIEW_ID, &v.title, 720.0, |ui| {
        if let Some(n) = &v.note {
            ui.colored_label(ui.visuals().warn_fg_color, n);
        }
        let mut text = v.text.as_str();
        ui.add(egui::TextEdit::multiline(&mut text).code_editor().desired_width(f32::INFINITY));
        crate::dialog::buttons(ui, |ui| {
            if ui.button("Copy").on_hover_text("Copy the whole file").clicked() {
                ui.ctx().copy_text(v.text.to_string());
            }
        });
    });
    if close {
        ui.data_mut(|d| d.insert_temp::<Option<Viewing>>(id, None));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, copies: usize) -> EmbeddedFile {
        let c = FileCopy { data: b"x".to_vec(), logged: vec![0.0], missing: vec![] };
        EmbeddedFile { name: name.into(), copies: vec![c; copies] }
    }

    /// Names keep the file's own name, never a folder the log names, and number copies.
    #[test]
    fn names_to_save_under() {
        assert_eq!(file_name(&file("@SYS/uarts.txt", 1), 1), "uarts.txt");
        assert_eq!(file_name(&file("@SYS/uarts.txt", 2), 2), "uarts-2.txt");
        assert_eq!(file_name(&file("hwdef", 2), 1), "hwdef-1");
        assert_eq!(file_name(&file("../../etc/x", 1), 1), "x");
        assert_eq!(file_name(&file("a:b*c", 1), 1), "a_b_c");
        assert_eq!(file_name(&file("@SYS/..", 1), 1), "file");
        assert_eq!(file_name(&file("", 1), 1), "file");
        assert_eq!(file_name(&file("a_long_name. .", 1), 1), "a_long_name", "Windows drops these");
    }

    #[test]
    fn missing_bytes_show() {
        let c = FileCopy { data: b"ab\0\0cd".to_vec(), logged: vec![], missing: vec![(2, 2)] };
        assert_eq!(view_text(&c), "ab░░cd");
        let c = FileCopy { data: b"a\xa3\x95b".to_vec(), logged: vec![], missing: vec![] };
        assert_eq!(view_text(&c), "a▒▒b");
        let c = FileCopy { data: b"a\0\x01\x7fb\tc\r\n".to_vec(), logged: vec![], missing: vec![] };
        assert_eq!(view_text(&c), "a▒▒▒b\tc\r\n", "control bytes");
    }

    /// Saving into a folder numbers a name that's taken instead of replacing it.
    #[test]
    fn saves_all_without_replacing() {
        let dir = std::env::temp_dir().join(format!("strake-files-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("uarts.txt"), b"mine").unwrap();
        let files = [file("@SYS/uarts.txt", 1), file("defaults.parm", 2)];
        assert_eq!(save_all_to(&files, &dir).unwrap(), 3);
        assert_eq!(std::fs::read(dir.join("uarts.txt")).unwrap(), b"mine");
        assert_eq!(std::fs::read(dir.join("uarts (2).txt")).unwrap(), b"x");
        assert!(dir.join("defaults-1.parm").exists() && dir.join("defaults-2.parm").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
