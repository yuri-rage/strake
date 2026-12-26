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
    /// The unit to show for it (a field's own unit, when it is only a field, otherwise).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
}

impl CustomDef {
    pub fn new(name: impl Into<String>, expr: impl Into<String>) -> Self {
        CustomDef { name: name.into(), expr: expr.into(), unit: None }
    }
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

/// The unit set for a name, if one is.
///
/// One that is only another's name (an alias) without a unit of its own takes that one's.
pub fn unit_of(name: &str) -> Option<String> {
    let s = read();
    let mut name = name;
    // (bounded: a hand-edited file can hold a loop)
    for _ in 0..=s.defs.len() {
        let d = s.defs.iter().find(|d| d.name == name)?;
        if d.unit.is_some() {
            return d.unit.clone();
        }
        name = d.expr.trim();
    }
    None
}

/// The custom series names `expr` uses, directly or through other definitions in `defs`.
pub fn names_used(expr: &str, defs: &[CustomDef]) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    let mut todo: Vec<String> = expr::parse(expr).map(|e| e.names()).unwrap_or_default();
    while let Some(n) = todo.pop() {
        if seen.contains(&n) {
            continue;
        }
        if let Some(d) = defs.iter().find(|d| d.name == n) {
            todo.extend(expr::parse(&d.expr).map(|e| e.names()).unwrap_or_default());
        }
        seen.push(n);
    }
    seen
}

/// The names defined differently in `a` and `b` (added, removed or changed).
pub fn changed_names(a: &[CustomDef], b: &[CustomDef]) -> Vec<String> {
    let differs = |d: &CustomDef, other: &[CustomDef]| other.iter().find(|o| o.name == d.name) != Some(d);
    let mut out: Vec<String> = a.iter().filter(|d| differs(d, b)).map(|d| d.name.clone()).collect();
    let more: Vec<String> =
        b.iter().filter(|d| differs(d, a) && !out.contains(&d.name)).map(|d| d.name.clone()).collect();
    out.extend(more);
    out
}

/// Tests that change the app-wide definitions hold this, so they don't see each other's.
#[cfg(test)]
pub(crate) static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// [`TEST_LOCK`], held by a test that sets definitions or depends on there being none (the
/// Fields pane lists them above the log's messages, so they move what a GUI test clicks).
/// The definitions are cleared when it is dropped, so none outlive the test that set them.
#[cfg(test)]
pub(crate) struct TestHold(#[allow(dead_code)] std::sync::MutexGuard<'static, ()>);

#[cfg(test)]
pub(crate) fn test_hold() -> TestHold {
    TestHold(TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner()))
}

#[cfg(test)]
impl Drop for TestHold {
    fn drop(&mut self) {
        if !read().defs.is_empty() {
            set_all(Vec::new());
        }
    }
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
    if matches!(name, "pi" | "PI" | "e" | "and" | "or")
        || expr::FUNCTIONS.iter().copied().chain(expr::message_functions()).any(|f| f.name == name)
    {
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
    // Saved first: a change that can't be kept isn't made at all.
    save(&defs)?;
    s.defs = defs;
    s.generation += 1;
    Ok(())
}

/// Remove a definition, unless another uses it, and save the list.
pub fn remove(name: &str) -> Result<(), String> {
    let mut s = write();
    let users = users_of(&s.defs, name);
    if !users.is_empty() {
        return Err(format!("{name} is used by {}", users.join(", ")));
    }
    let defs: Vec<CustomDef> = s.defs.iter().filter(|d| d.name != name).cloned().collect();
    save(&defs)?;
    s.defs = defs;
    s.generation += 1;
    Ok(())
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
/// or invalid beside the user's own definitions (a cycle, say), to tell the user, and how
/// many were added.
pub fn merge(incoming: &[CustomDef]) -> Result<(usize, Vec<String>), String> {
    let mut s = write();
    let (defs, skipped) = merged(&s.defs, incoming);
    let added = defs.len() - s.defs.len();
    if added > 0 {
        save(&defs)?;
        s.defs = defs;
        s.generation += 1;
    }
    Ok((added, skipped))
}

/// `defs` with `incoming` added as [`merge`] does, and the names not taken.
fn merged(defs: &[CustomDef], incoming: &[CustomDef]) -> (Vec<CustomDef>, Vec<String>) {
    let mut out = defs.to_vec();
    let mut skipped = Vec::new();
    let mut todo: Vec<&CustomDef> = Vec::new();
    for d in incoming {
        match out.iter().find(|x| x.name == d.name) {
            Some(x) if !same_def(x, d) => skipped.push(d.name.clone()),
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

/// The same definition: the same expression (spacing aside) and unit.
fn same_def(a: &CustomDef, b: &CustomDef) -> bool {
    let same_expr =
        a.expr == b.expr || matches!((expr::parse(&a.expr), expr::parse(&b.expr)), (Ok(x), Ok(y)) if x == y);
    same_expr && a.unit == b.unit
}

// ---------------------------------------------------------------- editor

/// The editor dialog's state, kept in egui's memory so any pane can open it.
#[derive(Clone, Default)]
struct Editing {
    /// The definition being changed; None for a new one.
    was: Option<String>,
    name: String,
    expr: String,
    unit: String,
    /// The plot expression it was started from (Save as custom series…): the plots showing
    /// it take the name once it is saved.
    from: Option<String>,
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
    let unit = was.and_then(unit_of).unwrap_or_default();
    let from = (was.is_none() && !expr.trim().is_empty()).then(|| expr.trim().to_string());
    let expr = was.and_then(get).unwrap_or_else(|| expr.trim().to_string());
    let e = Editing { was: was.map(str::to_string), name, expr, unit, from, ..Default::default() };
    ctx.data_mut(|d| d.insert_temp(editor_id(), e));
}

/// The editor dialog, while open.
pub fn editor_window(ctx: &egui::Context, st: &mut crate::state::AppState) {
    let Some(mut e) = ctx.data(|d| d.get_temp::<Editing>(editor_id())) else { return };
    let checked = with_def(&all(), e.was.as_deref(), CustomDef::new(e.name.trim(), e.expr.clone()));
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
        ui.label("Unit (optional)");
        let r = ui.add(egui::TextEdit::singleline(&mut e.unit).hint_text("deg").desired_width(120.0));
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
             Custom series are kept between sessions, and saved workspaces carry those their plots use. \
             The unit shows in legends and on the axis; without one, an alias of a field keeps the field's.",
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
    let unit = Some(e.unit.trim().to_string()).filter(|u| !u.is_empty());
    let def = CustomDef { name: e.name.trim().to_string(), expr: e.expr.trim().to_string(), unit };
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
                // Saved from a plot's series: the plots showing that expression use the name.
                if let Some(from) = &e.from {
                    st.named_custom.push((from.clone(), name.clone()));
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

// ---------------------------------------------------------------- import / export

/// Write every definition to `p` (the same format as the store), to share or move them.
pub fn export_to(p: &std::path::Path) -> anyhow::Result<usize> {
    let defs = all();
    let text = ron::ser::to_string_pretty(&defs, ron::ser::PrettyConfig::default())?;
    crate::util::write_atomic(p, text.as_bytes())?;
    Ok(defs.len())
}

/// Add the definitions in `p` as a saved workspace's are added ([`merge`]): a name already
/// defined keeps its own definition. Returns how many were added and the names not taken.
pub fn import_from(p: &std::path::Path) -> anyhow::Result<(usize, Vec<String>)> {
    let incoming = read_file(p)?;
    if incoming.is_empty() {
        anyhow::bail!("{} has no custom series", p.display());
    }
    merge(&incoming).map_err(|e| anyhow::anyhow!(e))
}

/// Ask for a file and add the custom series in it, with a notice of what happened.
pub fn import_dialog(st: &mut crate::state::AppState) {
    let Some(p) = crate::dialogs::dialog(crate::dialogs::Dir::Open)
        .add_filter("Custom series", &["ron"])
        .pick_file()
        .inspect(|p| crate::dialogs::used(crate::dialogs::Dir::Open, p))
    else {
        return;
    };
    match import_from(&p) {
        Ok((added, skipped)) if skipped.is_empty() => {
            st.notices.push((format!("Imported {added} custom series from {}", p.display()), false))
        }
        Ok((added, skipped)) => st.notices.push((
            format!(
                "Imported {added} custom series; kept your own {} (defined differently here, or not valid beside yours)",
                skipped.join(", ")
            ),
            false,
        )),
        Err(e) => st.notices.push((format!("Couldn't import custom series: {e:#}"), true)),
    }
}

/// Ask where to save, and write every custom series there.
pub fn export_dialog(st: &mut crate::state::AppState) {
    if all().is_empty() {
        st.notices.push(("There are no custom series to export".into(), false));
        return;
    }
    let Some(p) = crate::dialogs::dialog(crate::dialogs::Dir::Save)
        .set_file_name("custom_series.ron")
        .add_filter("Custom series", &["ron"])
        .save_file()
        .inspect(|p| crate::dialogs::used(crate::dialogs::Dir::Save, p))
    else {
        return;
    };
    match export_to(&p) {
        Ok(n) => st.notices.push((format!("Wrote {n} custom series to {}", p.display()), false)),
        Err(e) => st.notices.push((format!("Couldn't export custom series: {e:#}"), true)),
    }
}

/// The Import… and Export… items, for the menus that offer them.
pub fn file_items(ui: &mut egui::Ui, st: &mut crate::state::AppState) {
    if ui
        .button("Import custom series…")
        .on_hover_text("Add the custom series in a .ron file; yours are kept")
        .clicked()
    {
        ui.close();
        import_dialog(st);
    }
    let any = !all().is_empty();
    if ui
        .add_enabled(any, egui::Button::new("Export custom series…"))
        .on_hover_text("Every custom series, to a .ron file to share or move")
        .clicked()
    {
        ui.close();
        export_dialog(st);
    }
}

// ---------------------------------------------------------------- file

const FILE: &str = "custom_series.ron";

fn path() -> Option<std::path::PathBuf> {
    crate::presets::config_dir().map(|d| d.join(FILE))
}

/// Read the saved definitions into the store (none if there is no file yet). Returns the
/// names that aren't valid (the file edited by hand: a name taken twice, a cycle, no field):
/// kept as they are, so saving loses nothing, but the user is told.
pub fn load() -> anyhow::Result<Vec<String>> {
    let Some(p) = path() else { return Ok(Vec::new()) };
    let defs = read_file(&p)?;
    let (_, bad) = merged(&[], &defs);
    set_all(defs);
    Ok(bad)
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
        CustomDef::new(name, expr)
    }

    #[test]
    fn merging_takes_valid_new_definitions_only() {
        let d = |n: &str, e: &str| CustomDef::new(n, e);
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
    fn merging_compares_meaning_and_unit() {
        let mine = [d("A", "GPS.Alt*2")];
        let (_, skipped) = merged(&mine, &[d("A", "GPS.Alt * 2")]);
        assert!(skipped.is_empty(), "spacing alone is no difference");
        let with_unit = CustomDef { unit: Some("ft".into()), ..d("A", "GPS.Alt*2") };
        let (_, skipped) = merged(&mine, &[with_unit]);
        assert_eq!(skipped, ["A"], "a different unit is");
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

    #[test]
    fn names_used_and_changed() {
        let defs = vec![d("A", "GPS.Alt"), d("B", "A * 2"), d("C", "ATT.Roll")];
        let mut used = names_used("abs(B) + 1", &defs);
        used.sort();
        assert_eq!(used, ["A", "B"]);
        assert!(names_used("ATT.Roll", &defs).is_empty());
        let mut later = defs.clone();
        later[0].expr = "GPS.Alt + 1".into();
        later[2].unit = Some("deg".into());
        later.push(d("D", "C"));
        let mut changed = changed_names(&defs, &later);
        changed.sort();
        assert_eq!(changed, ["A", "C", "D"], "an expression, a unit, a new one");
        assert_eq!(changed_names(&later, &defs).len(), 3, "and the other way");
    }

    #[test]
    fn a_unit_is_optional_in_the_file() {
        let old: Vec<CustomDef> = ron::from_str(r#"[(name: "A", expr: "GPS.Alt")]"#).unwrap();
        assert_eq!(old[0].unit, None);
        let text = ron::to_string(&vec![CustomDef { unit: Some("m".into()), ..d("A", "GPS.Alt") }]).unwrap();
        assert!(text.contains("unit"));
        assert!(!ron::to_string(&old).unwrap().contains("unit"), "no unit: not written");
    }
}
