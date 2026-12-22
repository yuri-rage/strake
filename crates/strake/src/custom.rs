//! Custom series: named expressions such as `RollErr = ATT.DesRoll - ATT.Roll`. A name
//! works in any expression (`abs(RollErr)`), on any open log whose fields it uses. The
//! definitions are kept in `custom_series.ron` in the configuration folder, beside the
//! saved workspaces.
//!
//! The definitions are app-wide, behind a lock, rather than in `AppState`: every pane
//! evaluates series through `LoadedLog::series`, which has no state to pass them in. A
//! generation number tells the series caches when a definition changed.

use std::sync::RwLock;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CustomDef {
    pub name: String,
    pub expr: String,
}

struct Store {
    defs: Vec<CustomDef>,
    generation: u64,
}

static STORE: RwLock<Store> = RwLock::new(Store { defs: Vec::new(), generation: 0 });

fn read() -> std::sync::RwLockReadGuard<'static, Store> {
    STORE.read().unwrap_or_else(|e| e.into_inner())
}

fn write() -> std::sync::RwLockWriteGuard<'static, Store> {
    STORE.write().unwrap_or_else(|e| e.into_inner())
}

/// The definitions, in the order they were made.
pub fn all() -> Vec<CustomDef> {
    read().defs.clone()
}

/// Changes whenever a definition does: what series caches compare against.
pub fn generation() -> u64 {
    read().generation
}

/// The expression a name stands for.
pub fn get(name: &str) -> Option<String> {
    read().defs.iter().find(|d| d.name == name).map(|d| d.expr.clone())
}

/// Replace every definition (at startup, from the file).
pub fn set_all(defs: Vec<CustomDef>) {
    let mut s = write();
    s.defs = defs;
    s.generation += 1;
}

/// Parse an expression and replace the custom series names in it with their definitions.
pub fn parse(s: &str) -> Result<expr::Expr, expr::Error> {
    let defs = read();
    expand_with(&defs.defs, s)
}

fn expand_with(defs: &[CustomDef], s: &str) -> Result<expr::Expr, expr::Error> {
    let e = expr::parse(s)?;
    if e.names().is_empty() {
        return Ok(e);
    }
    let lookup = |n: &str| defs.iter().find(|d| d.name == n).and_then(|d| expr::parse(&d.expr).ok());
    e.expand(&lookup)
}

/// Why `name` can't name a custom series, if it can't.
fn check_name(name: &str) -> Result<(), String> {
    let mut chars = name.chars();
    let ok_start = chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
    if !ok_start || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err("Use letters, digits and _, starting with a letter (no dots, which mark fields)".into());
    }
    if matches!(name, "pi" | "PI" | "e") || expr::FUNCTIONS.iter().any(|f| f.name == name) {
        return Err(format!("{name} is a built-in name"));
    }
    Ok(())
}

/// `defs` with `def` added, or replacing the definition named `was` (a rename keeps its
/// place), if the result is valid: a free name, and an expression that parses, uses at
/// least one field once expanded and doesn't lead back to itself.
pub fn with_def(defs: &[CustomDef], was: Option<&str>, def: CustomDef) -> Result<Vec<CustomDef>, String> {
    check_name(&def.name)?;
    if def.expr.trim().is_empty() {
        return Err("Type the expression it stands for".into());
    }
    if was != Some(def.name.as_str()) && defs.iter().any(|d| d.name == def.name) {
        return Err(format!("There is already a custom series called {}", def.name));
    }
    if let Some(old) = was.filter(|w| *w != def.name) {
        let users = users_of(defs, old);
        if !users.is_empty() {
            return Err(format!("{old} is used by {}: it can't be renamed", users.join(", ")));
        }
    }
    let mut out = defs.to_vec();
    match was.and_then(|w| out.iter().position(|d| d.name == w)) {
        Some(i) => out[i] = def.clone(),
        None => out.push(def.clone()),
    }
    let e = expand_with(&out, &def.expr).map_err(|e| e.to_string())?;
    if e.fields().is_empty() {
        return Err("The expression needs at least one field (MSG.Field) to provide its timestamps".into());
    }
    Ok(out)
}

/// The other definitions that use `name`.
pub fn users_of(defs: &[CustomDef], name: &str) -> Vec<String> {
    defs.iter()
        .filter(|d| d.name != name && expr::parse(&d.expr).is_ok_and(|e| e.names().iter().any(|n| n == name)))
        .map(|d| d.name.clone())
        .collect()
}

/// Add or change a definition (see [`with_def`]) and save the list.
pub fn upsert(was: Option<&str>, def: CustomDef) -> Result<(), String> {
    let mut s = write();
    let defs = with_def(&s.defs, was, def)?;
    s.defs = defs;
    s.generation += 1;
    save(&s.defs)
}

/// Remove a definition, unless another uses it, and save the list.
pub fn remove(name: &str) -> Result<(), String> {
    let mut s = write();
    let users = users_of(&s.defs, name);
    if !users.is_empty() {
        return Err(format!("{name} is used by {}", users.join(", ")));
    }
    s.defs.retain(|d| d.name != name);
    s.generation += 1;
    save(&s.defs)
}

/// The definitions `exprs` use, directly or through other definitions, in the order of
/// the list: what a saved workspace carries with its series.
pub fn used_by(exprs: &[String]) -> Vec<CustomDef> {
    let s = read();
    let mut want: Vec<String> = Vec::new();
    let mut todo: Vec<String> = exprs.iter().filter_map(|e| expr::parse(e).ok()).flat_map(|e| e.names()).collect();
    while let Some(n) = todo.pop() {
        if want.contains(&n) {
            continue;
        }
        if let Some(d) = s.defs.iter().find(|d| d.name == n) {
            todo.extend(expr::parse(&d.expr).map(|e| e.names()).unwrap_or_default());
            want.push(n);
        }
    }
    s.defs.iter().filter(|d| want.contains(&d.name)).cloned().collect()
}

/// Add the definitions a saved workspace carries, and save the list. A name already
/// defined keeps its own definition. Returns the names not taken: defined differently here,
/// or invalid beside the user's own definitions (a cycle, say), to tell the user.
pub fn merge(incoming: &[CustomDef]) -> Result<Vec<String>, String> {
    let mut s = write();
    let (defs, skipped) = merged(&s.defs, incoming);
    if defs.len() != s.defs.len() {
        s.defs = defs;
        s.generation += 1;
        save(&s.defs)?;
    }
    Ok(skipped)
}

/// `defs` with `incoming` added as [`merge`] does, and the names not taken.
fn merged(defs: &[CustomDef], incoming: &[CustomDef]) -> (Vec<CustomDef>, Vec<String>) {
    let mut out = defs.to_vec();
    let mut skipped = Vec::new();
    let mut todo: Vec<&CustomDef> = Vec::new();
    for d in incoming {
        match out.iter().find(|x| x.name == d.name) {
            Some(x) if x.expr != d.expr => skipped.push(d.name.clone()),
            Some(_) => {}
            None => todo.push(d),
        }
    }
    // Each only if valid with the rest: in rounds, as one may use another later in the list.
    loop {
        let before = todo.len();
        todo.retain(|d| match with_def(&out, None, (*d).clone()) {
            Ok(next) => {
                out = next;
                false
            }
            Err(_) => true,
        });
        if todo.len() == before {
            break;
        }
    }
    skipped.extend(todo.into_iter().map(|d| d.name.clone()));
    (out, skipped)
}

// ---------------------------------------------------------------- editor

/// The editor dialog's state, kept in egui's memory so any pane can open it.
#[derive(Clone, Default)]
struct Editing {
    /// The definition being changed; None for a new one.
    was: Option<String>,
    name: String,
    expr: String,
    /// The Name box has had its first focus (given once, not taken back every frame).
    focused: bool,
    /// How the expression fares on the log shown, by (log, definitions, expression):
    /// evaluated when one of them changes, not every frame.
    preview: Option<((usize, u64, String), String)>,
}

fn editor_id() -> egui::Id {
    egui::Id::unique("custom-series-editor")
}

/// Open the editor: on the definition named `was`, or on a new one starting from `expr`.
pub fn open_editor(ctx: &egui::Context, was: Option<&str>, expr: &str) {
    let name = was.map(str::to_string).unwrap_or_default();
    let expr = was.and_then(get).unwrap_or_else(|| expr.trim().to_string());
    let e = Editing { was: was.map(str::to_string), name, expr, ..Default::default() };
    ctx.data_mut(|d| d.insert_temp(editor_id(), e));
}

/// The editor dialog, while open.
pub fn editor_window(ctx: &egui::Context, st: &mut crate::state::AppState) {
    let Some(mut e) = ctx.data(|d| d.get_temp::<Editing>(editor_id())) else { return };
    let checked =
        with_def(&all(), e.was.as_deref(), CustomDef { name: e.name.trim().to_string(), expr: e.expr.clone() });
    let log = st.current_log().map(|l| l.log.clone());
    let mut save = false;
    let mut delete = false;
    let title = if e.was.is_some() { "Edit custom series" } else { "New custom series" };
    let closed = crate::dialog::modal(ctx, "custom-series", title, 460.0, |ui| {
        ui.label("Name");
        let r = ui.add(egui::TextEdit::singleline(&mut e.name).hint_text("RollErr").desired_width(f32::INFINITY));
        if e.was.is_none() && !e.focused {
            r.request_focus();
            e.focused = true;
        }
        ui.label("Expression");
        let r = ui.add(
            egui::TextEdit::singleline(&mut e.expr)
                .font(egui::TextStyle::Monospace)
                .hint_text("ATT.DesRoll - ATT.Roll")
                .desired_width(f32::INFINITY),
        );
        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            save = true;
        }
        match (&checked, &log) {
            (Err(err), _) if !e.name.trim().is_empty() && !e.expr.trim().is_empty() => {
                ui.label(egui::RichText::new(err).color(ui.visuals().error_fg_color));
            }
            (Ok(defs), Some(log)) => {
                // How it fares on the log shown: a missing field isn't an error, as the
                // series is for any log that has it.
                let key = (std::sync::Arc::as_ptr(log) as usize, generation(), e.expr.clone());
                if e.preview.as_ref().is_none_or(|(k, _)| *k != key) {
                    let text = match expand_with(defs, &e.expr).and_then(|x| expr::eval(log, &x)) {
                        Ok(s) => format!("{} samples in this log", s.values.len()),
                        Err(err) => format!("Not in this log: {err}"),
                    };
                    e.preview = Some((key, text));
                }
                crate::dialog::note(ui, e.preview.as_ref().map(|p| p.1.clone()).unwrap_or_default());
            }
            _ => {}
        }
        crate::dialog::note(
            ui,
            "Use the name in any expression, such as abs(RollErr), on any log with its fields. \
             Custom series are kept between sessions, and saved workspaces carry those their plots use.",
        );
        crate::dialog::buttons(ui, |ui| {
            if ui.add_enabled(checked.is_ok(), egui::Button::new("Save")).clicked() {
                save = true;
            }
            if let Some(was) = &e.was {
                let users = users_of(&all(), was);
                let r = ui.add_enabled(users.is_empty(), egui::Button::new("Delete"));
                if r.on_disabled_hover_text(format!("Used by {}", users.join(", "))).clicked() {
                    delete = true;
                }
            }
        });
    });
    let def = CustomDef { name: e.name.trim().to_string(), expr: e.expr.trim().to_string() };
    let done = if delete {
        let name = e.was.clone().unwrap_or_default();
        match remove(&name) {
            Ok(()) => st.notices.push((format!("Deleted custom series {name}"), false)),
            Err(err) => st.notices.push((format!("Couldn't delete {name}: {err}"), true)),
        }
        true
    } else if save && checked.is_ok() {
        let name = def.name.clone();
        match upsert(e.was.as_deref(), def) {
            Ok(()) => {
                if let Some(old) = e.was.as_ref().filter(|w| **w != name) {
                    st.renamed_custom.push((old.clone(), name.clone()));
                }
                st.notices.push((format!("Saved custom series {name}"), false))
            }
            Err(err) => st.notices.push((format!("Couldn't save {name}: {err}"), true)),
        }
        true
    } else {
        closed
    };
    ctx.data_mut(|d| {
        if done {
            d.remove::<Editing>(editor_id());
        } else {
            d.insert_temp(editor_id(), e);
        }
    });
}

// ---------------------------------------------------------------- file

const FILE: &str = "custom_series.ron";

fn path() -> Option<std::path::PathBuf> {
    crate::presets::config_dir().map(|d| d.join(FILE))
}

/// Read the saved definitions into the store (none if there is no file yet).
pub fn load() -> anyhow::Result<()> {
    if let Some(p) = path() {
        set_all(read_file(&p)?);
    }
    Ok(())
}

fn read_file(p: &std::path::Path) -> anyhow::Result<Vec<CustomDef>> {
    match std::fs::read_to_string(p) {
        Ok(s) => ron::from_str(&s).map_err(|e| anyhow::anyhow!("{} could not be read: {e}", p.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(anyhow::anyhow!("{}: {e}", p.display())),
    }
}

fn save(defs: &[CustomDef]) -> Result<(), String> {
    let Some(p) = path() else { return Err("no configuration folder".into()) };
    store_at(&p, defs).map_err(|e| format!("{e:#}"))
}

/// Write the definitions. A file that is there but can't be read (edited by hand, or from
/// a newer version) is never replaced: it would lose what it holds.
fn store_at(p: &std::path::Path, defs: &[CustomDef]) -> anyhow::Result<()> {
    read_file(p)?;
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = ron::ser::to_string_pretty(defs, ron::ser::PrettyConfig::default())?;
    crate::util::write_atomic(p, text.as_bytes())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(name: &str, expr: &str) -> CustomDef {
        CustomDef { name: name.into(), expr: expr.into() }
    }

    #[test]
    fn merging_takes_valid_new_definitions_only() {
        let d = |n: &str, e: &str| CustomDef { name: n.into(), expr: e.into() };
        let mine = vec![d("A", "B2 + 1"), d("B2", "GPS.Alt"), d("Same", "GPS.Spd")];
        // B uses C, which comes after it; Loop would make a cycle with A; Same differs.
        let incoming = [d("B", "C * 2"), d("C", "ATT.Roll"), d("B2", "GPS.Alt"), d("Same", "GPS.Hdg")];
        let (out, skipped) = merged(&mine, &incoming);
        let names: Vec<_> = out.iter().map(|x| x.name.as_str()).collect();
        assert_eq!(names, ["A", "B2", "Same", "C", "B"]);
        assert_eq!(skipped, ["Same"]);
        let (_, skipped) = merged(&[d("X", "Y + GPS.Alt")], &[d("Y", "X * 2")]);
        assert_eq!(skipped, ["Y"], "a cycle with the user's own is not taken");
    }

    #[test]
    fn definitions_are_checked() {
        let defs = vec![d("Err", "ATT.DesRoll - ATT.Roll")];
        let ok = with_def(&defs, None, d("AbsErr", "abs(Err)")).unwrap();
        assert_eq!(ok.len(), 2);
        let err = |was: Option<&str>, def: CustomDef| with_def(&ok, was, def).unwrap_err();
        assert!(err(None, d("Err", "ATT.Roll")).contains("already"));
        assert!(err(None, d("abs", "ATT.Roll")).contains("built-in"));
        assert!(err(None, d("pi", "ATT.Roll")).contains("built-in"));
        assert!(err(None, d("A.B", "ATT.Roll")).contains("letters"));
        assert!(err(None, d("1x", "ATT.Roll")).contains("letters"));
        assert!(err(None, d("K", "2 * 3")).contains("field"));
        assert!(err(None, d("K", "Nope + 1")).contains("unknown name"));
        // Err -> AbsErr -> Err
        assert!(err(Some("Err"), d("Err", "AbsErr + ATT.Roll")).contains("refers to itself"));
        assert!(err(Some("Err"), d("Err2", "ATT.Roll")).contains("used by AbsErr"));
        // editing in place keeps the name free and the place in the list
        let edited = with_def(&ok, Some("Err"), d("Err", "ATT.Roll - ATT.DesRoll")).unwrap();
        assert_eq!(edited[0], d("Err", "ATT.Roll - ATT.DesRoll"));
        // renaming one nothing uses
        let renamed = with_def(&ok, Some("AbsErr"), d("AE", "abs(Err)")).unwrap();
        assert_eq!(renamed[1].name, "AE");
        assert_eq!(users_of(&ok, "Err"), ["AbsErr"]);
    }

    #[test]
    fn file_round_trips_and_an_unreadable_one_is_kept() {
        let dir = std::env::temp_dir().join(format!("strake-custom-{}", std::process::id()));
        let p = dir.join(FILE);
        let defs = vec![d("Err", "ATT.DesRoll - ATT.Roll"), d("AbsErr", "abs(Err)")];
        store_at(&p, &defs).unwrap();
        assert_eq!(read_file(&p).unwrap(), defs);
        std::fs::write(&p, "not ron (").unwrap();
        assert!(store_at(&p, &defs).is_err());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "not ron (");
        let _ = std::fs::remove_dir_all(dir);
    }
}
