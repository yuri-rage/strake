//! MAVExplorer's commands, typed in the command palette, mapped to Strake's own features:
//! `graph ATT.Roll ATT.DesRoll` opens a real plot, `param RATE*` filters Parameters, and so
//! on. A command without an equivalent says so and names the nearest one. Checked against
//! MAVProxy's MAVExplorer.py (its `command_map`). `add`, which MAVExplorer doesn't have, takes
//! what `graph` does and adds it to the active plot.

use super::actions::ExportKind;
use super::palette::{Cmd, Entry};
use super::*;

/// MAVExplorer's commands: name, arguments, and what Strake does with them.
pub(crate) const COMMANDS: [(&str, &str, &str); 24] = [
    ("graph", "EXPR… | NAME", "plot expressions, or a preset by name, in a new plot"),
    ("graphs", "NAME", "a preset in a new plot"),
    ("param", "[WILDCARD | help NAME | diff]", "Parameters, filtered"),
    ("paramchange", "[WILDCARD]", "parameter changes in Events & messages"),
    ("messages", "[WILDCARD]", "text, events and errors in Events & messages"),
    ("dump", "MSG", "a message's rows in Rows"),
    ("stats", "", "Info"),
    ("devid", "", "device IDs in Info"),
    ("map", "[FILE.kml]", "Map (or export KML)"),
    ("map3d", "", "3D view"),
    ("fft", "", "Spectrum"),
    ("magfit", "", "MAGFit"),
    ("mission", "[save FILE]", "Map (or export missions)"),
    ("find", "TEXT", "Fields, filtered"),
    ("logmessage", "help MSG", "Fields, filtered to a message"),
    ("loadLog", "PATH", "open a log (Tab completes the path)"),
    ("save", "", "save the active plot as a preset"),
    ("help", "", "this list"),
    ("exit", "", "quit"),
    ("condition", "[EXPR | clear]", "analyze only where EXPR is true (the plots' Filter)"),
    ("set", "", "no equivalent: Preferences"),
    ("reload", "", "no equivalent"),
    ("file", "[NAME [DEST]]", "files in the log, in Info (or save them)"),
    ("locationAnalysis", "", "no equivalent"),
];

/// Commands MAVExplorer has that Strake doesn't, with the nearest thing it has.
fn no_equivalent(name: &str) -> Option<&'static str> {
    Some(match name {
        "set" => "set: settings are in Preferences and in each pane's own controls",
        "reload" => "reload: presets are read at start; File → Reload tlogs re-reads .tlog files",
        "locationanalysis" => {
            "locationAnalysis: not in Strake: it sends the track to an online geocoder. The Map shows where \
             the log was flown"
        }
        _ => return None,
    })
}

/// The path typed after `loadLog`, as the file it names: quotes around it and a shell's
/// `\ ` before a space are dropped, and `~` is the home folder. A relative path is from
/// the folder of the log in view (where the next log usually is) if it names a file there,
/// else from the folder Strake started in.
pub(super) fn typed_path(typed: &str, beside: Option<&std::path::Path>) -> std::path::PathBuf {
    use std::path::PathBuf;
    let t = typed.trim();
    let t = match t.strip_prefix('"').or_else(|| t.strip_prefix('\'')) {
        Some(inner) => inner.trim_end_matches(['"', '\'']).to_string(),
        None => t.replace("\\ ", " "),
    };
    let home = || std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
    let path = match t.strip_prefix('~') {
        Some(after) if after.is_empty() || after.starts_with(['/', '\\']) => match home() {
            Some(h) => h.join(after.trim_start_matches(['/', '\\'])),
            None => PathBuf::from(&t),
        },
        _ => PathBuf::from(&t),
    };
    if path.is_absolute() {
        return path;
    }
    match beside.map(|dir| dir.join(&path)) {
        Some(p) if p.exists() || !path.exists() => p,
        _ => path,
    }
}

/// `word` names a MAVExplorer command (any case).
pub(super) fn is_command(word: &str) -> bool {
    COMMANDS.iter().any(|(name, _, _)| name.eq_ignore_ascii_case(word))
}

/// A wildcard as MAVExplorer takes it, for a Strake filter: `*` alone means everything.
fn wildcard(args: &[&str]) -> String {
    let w = args.join(" ");
    if w == "*" {
        String::new()
    } else {
        w
    }
}

/// Whether `text`, typed after "add", names the action `label` ("Add note at the cursor…"):
/// as its start, or, from two words on, by the starts of its words ("add map widget"). One
/// letter is too little to tell: it may start a field ("add a" on the way to ATT.Roll).
fn names_action(label: &str, text: &str) -> bool {
    let label = label.to_lowercase();
    let Some(label) = label.strip_prefix("add ") else { return false };
    let text = text.to_lowercase();
    let words: Vec<&str> = text.split_whitespace().collect();
    text.trim().chars().count() > 1
        && (label.starts_with(&words.join(" "))
            || (words.len() > 1 && words.iter().all(|w| label.split_whitespace().any(|l| l.starts_with(w)))))
}

impl App {
    /// Whether `text`, typed after "add", names one of the palette's own Add actions (not
    /// the line that lists `add` itself).
    pub(super) fn names_add_action(&mut self, text: &str) -> bool {
        self.commands().iter().any(|e| !matches!(e.cmd, Cmd::Complete(_)) && names_action(&e.label, text))
    }

    /// The folder of the log in view, where `loadLog` looks first for a relative path.
    pub(super) fn log_folder(&self) -> Option<std::path::PathBuf> {
        self.st.current_log()?.log.path.as_ref()?.parent().map(std::path::Path::to_path_buf)
    }

    /// The palette's line for a typed MAVExplorer command: what Enter will do, or why it
    /// can't. `None` when the text doesn't start with one.
    pub(super) fn typed(&mut self, query: &str) -> Option<Entry> {
        let trimmed = query.trim();
        let (name, rest) = trimmed.split_once(char::is_whitespace).unwrap_or((trimmed, ""));
        if name.is_empty() {
            return None;
        }
        let name = name.to_ascii_lowercase();
        // The text after the command as typed: a path or filter keeps its spaces.
        let rest = rest.trim().to_string();
        let args: Vec<&str> = rest.split_whitespace().collect();
        // Subcommands and file types in any case, as MAVExplorer takes them.
        let sub = args.first().map(|a| a.to_ascii_lowercase()).unwrap_or_default();
        let ok = |label: String, cmd: Cmd| Some(Entry::new("MAVExplorer", label, cmd));
        let no = |label: String| Some(Entry::new("MAVExplorer", label, Cmd::Nothing).enabled(false));
        if let Some(why) = no_equivalent(&name) {
            return no(why.to_string());
        }
        // "add" alone, or naming one of the palette's own actions (Add note…), is a search.
        if name == "add" && (args.is_empty() || self.names_add_action(&rest)) {
            return None;
        }
        // Commands that read the log need one open.
        let needs_log = matches!(
            name.as_str(),
            "add" | "graph" | "graphs" | "param" | "paramchange" | "messages" | "dump" | "find"
        ) || (name == "mission" && sub == "save")
            || (name == "map" && !args.is_empty());
        if needs_log && self.st.current_log().is_none() {
            return no(format!("{name}: open a log first"));
        }
        match name.as_str() {
            "graph" | "add" => {
                if args.is_empty() {
                    return no("graph EXPR…: type the expressions to plot".into());
                }
                if name == "graph" && rest.starts_with(':') {
                    return no("graph :N picks MAVExplorer's numbered graphs: use graphs NAME, or Presets".into());
                }
                let log = self.st.current_log().map(|l| l.log.clone());
                if let Err(e) = super::complete::check_spec(log.as_deref(), &rest) {
                    let (_, token) = crate::series_editor::token_at(&rest, rest.len());
                    let fields = !crate::series_editor::suggestions(log.as_deref(), token).is_empty();
                    let presets = !self.matching_presets(&rest, false).is_empty();
                    return match (fields, presets) {
                        // Words that name nothing to plot ("add widget") are a search.
                        (false, false) if name == "add" && !super::complete::looks_like_expr(&rest) => None,
                        (false, false) => no(format!("{name}: {e}")),
                        (true, false) => no(format!("{name}: \"{rest}\" isn't a field; pick one below")),
                        (false, true) => no(format!("{name}: \"{rest}\" isn't a field; pick a preset below")),
                        (true, true) => no(format!("{name}: \"{rest}\" isn't a field; pick a field or preset below")),
                    }
                    .map(|e| if name == "add" { e.group("Plot") } else { e });
                }
                if name == "add" {
                    let (label, cmd) = match self.st.shared.active_plot {
                        Some(_) => (format!("add: {rest} to the active plot"), Cmd::AddToActive(rest)),
                        None => (format!("add: {rest} in a new plot (none is active)"), Cmd::Graph(rest)),
                    };
                    return Some(Entry::new("Plot", label, cmd));
                }
                ok(format!("graph: plot {rest} in a new plot"), Cmd::Graph(rest))
            }
            "graphs" => {
                if args.is_empty() {
                    return no("graphs NAME: type part of a preset's name".into());
                }
                match self.matching_presets(&rest, true).into_iter().next() {
                    Some(e) => ok(format!("graphs: {} in a new plot", e.label), e.cmd),
                    None => no(format!("graphs: no preset for this log matches \"{rest}\"")),
                }
            }
            "param" => {
                let after = || wildcard(&args[1..]);
                match sub.as_str() {
                    "help" | "show" => ok(
                        match after() {
                            w if w.is_empty() => format!("param {sub}: Parameters, all"),
                            w => format!("param {sub}: Parameters, filtered to {w}"),
                        },
                        Cmd::ParamsFilter { filter: after(), non_default: false },
                    ),
                    "diff" => ok(
                        "param diff: Parameters, only those not at their default".into(),
                        Cmd::ParamsFilter { filter: after(), non_default: true },
                    ),
                    "save" | "savechanged" => {
                        no(format!("param {sub}: use Export in the Parameters pane (it saves .param files)"))
                    }
                    "download" => no("param download: Strake fetches parameter docs on its own".into()),
                    "check" => no("param check: no equivalent; Parameters marks values outside their range".into()),
                    _ => {
                        let w = wildcard(&args.iter().copied().filter(|a| *a != "-v").collect::<Vec<_>>());
                        let what = if w.is_empty() { "all".to_string() } else { format!("filtered to {w}") };
                        ok(format!("param: Parameters, {what}"), Cmd::ParamsFilter { filter: w, non_default: false })
                    }
                }
            }
            "paramchange" => ok(
                "paramchange: parameter changes in Events & messages".into(),
                Cmd::Events { filter: wildcard(&args), params_only: true },
            ),
            "messages" => {
                if rest.starts_with('!') {
                    return no("messages !…: Events & messages can't invert a filter".into());
                }
                ok(
                    "messages: text, events and errors in Events & messages".into(),
                    Cmd::Events { filter: wildcard(&args), params_only: false },
                )
            }
            "dump" => {
                let list: Vec<&str> = args
                    .iter()
                    .filter(|a| !a.starts_with("--"))
                    .flat_map(|a| a.split(','))
                    .filter(|m| !m.is_empty())
                    .collect();
                let Some(first) = list.first() else {
                    return no("dump MSG: type a message name, e.g. dump GPS or dump GPS[1]".into());
                };
                // The log's own spelling of it (MAVExplorer takes any case).
                let found = self
                    .st
                    .current_log()
                    .map(|l| l.log.messages.keys().find(|k| k.eq_ignore_ascii_case(first)).cloned());
                let msg = match found {
                    Some(Some(m)) => m,
                    Some(None) => return no(format!("dump: no {first} in this log")),
                    None => first.to_string(),
                };
                let more = if list.len() > 1 { " (it shows one message at a time)" } else { "" };
                ok(format!("dump: {msg} in Rows{more}"), Cmd::Dump(msg))
            }
            "stats" => ok("stats: Info".into(), Cmd::ShowPane("Info")),
            "file" if !args.is_empty() => {
                ok("file …: save the log's files into a folder".into(), Cmd::Export(ExportKind::Files))
            }
            "file" => ok("file: Info (it lists the log's files)".into(), Cmd::ShowPane("Info")),
            "devid" => ok("devid: Info (it lists the device IDs)".into(), Cmd::ShowPane("Info")),
            "map" => match args
                .iter()
                .map(|a| a.trim_matches(|c| c == '"' || c == '\'').to_ascii_lowercase())
                .find(|a| a.ends_with(".kml") || a.ends_with(".kmz"))
            {
                Some(f) if f.ends_with(".kmz") => {
                    ok("map …kmz: export the flight path as KMZ".into(), Cmd::Export(ExportKind::Kmz))
                }
                Some(_) => ok("map …kml: export the flight path as KML".into(), Cmd::Export(ExportKind::Kml)),
                None => ok("map: Map".into(), Cmd::ShowPane("Map")),
            },
            "map3d" => ok("map3d: 3D view".into(), Cmd::ShowPane("3D view")),
            "fft" => ok("fft: Spectrum".into(), Cmd::ShowPane("Spectrum")),
            "magfit" => ok("magfit: MAGFit".into(), Cmd::ShowPane("MAGFit")),
            "mission" => {
                if sub == "save" {
                    ok("mission save: export missions, fences and rally points".into(), Cmd::Export(ExportKind::Plans))
                } else {
                    ok("mission: Map".into(), Cmd::ShowPane("Map"))
                }
            }
            "find" => {
                if args.is_empty() {
                    return no("find TEXT: type part of a message or field name".into());
                }
                ok(format!("find: Fields, filtered to {rest}"), Cmd::Find(rest))
            }
            "logmessage" => match (sub.as_str(), args.get(1)) {
                ("help", Some(msg)) => ok(format!("logmessage help: {msg} in Fields"), Cmd::Find(msg.to_string())),
                ("download", _) => no("logmessage download: Strake has the message docs built in".into()),
                _ => no("logmessage help MSG: type a message name".into()),
            },
            "loadlog" => {
                if rest.trim_matches(['"', '\'']).is_empty() {
                    return no("loadLog PATH: type the log's path".into());
                }
                let beside = self.log_folder();
                let path = typed_path(&rest, beside.as_deref());
                let shown = path.display();
                if path.is_file() {
                    ok(format!("loadLog: open {shown}"), Cmd::OpenRecent(path))
                } else if path.is_dir() {
                    no(format!("loadLog: {shown} is a folder; pick a file below"))
                } else {
                    no(format!("loadLog: no file {shown}"))
                }
            }
            "save" => ok("save: save the active plot as a preset".into(), Cmd::SavePreset),
            "help" => ok(
                "help: MAVExplorer commands, in Help → Keys & exact times".into(),
                Cmd::Help(crate::help::Page::Controls),
            ),
            "exit" => ok("exit: quit Strake".into(), Cmd::Exit),
            "condition" => {
                let now = self.st.shared.filter.condition.clone();
                if args.is_empty() {
                    return match now.is_empty() {
                        true => no("condition EXPR: type a condition, e.g. condition GPS.Status >= 3".into()),
                        false => no(format!("condition is {now} (condition clear removes it)")),
                    };
                }
                if sub == "clear" && args.len() == 1 {
                    if now.is_empty() {
                        return no("condition clear: no condition is set".into());
                    }
                    return ok(format!("condition clear: stop filtering by {now}"), Cmd::SetCondition(String::new()));
                }
                if let Some(Err(e)) = self.st.current_log().map(|l| crate::time_filter::check(&rest, &l.log)) {
                    return no(format!("condition: {e}"));
                }
                ok(format!("condition: analyze only where {rest} is true"), Cmd::SetCondition(rest))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{names_action, typed_path};
    use std::path::PathBuf;

    #[test]
    fn add_names_the_palettes_own_actions() {
        let (note, map) = ("Add note at the cursor", "Add a Map widget to the video overlay");
        assert!(names_action(note, "note") && names_action(note, "NO") && names_action(note, "note  at"));
        assert!(names_action(map, "a map") && names_action(map, "map widget"));
        assert!(!names_action(note, "n") && !names_action(map, "a"), "one letter may start a field");
        // One word inside a name is more likely a field or preset.
        assert!(!names_action(map, "map"));
        assert!(!names_action(note, "ATT.Roll") && !names_action(note, "") && !names_action("Clear", "clear"));
    }

    #[test]
    fn typed_path_reads_as_a_shell_would() {
        let dir = std::env::temp_dir().join(format!("strake-typed-path-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a  b.bin");
        std::fs::write(&file, b"").unwrap();
        let abs = file.to_str().unwrap();
        // Absolute, quoted or not, and with a shell's escaped spaces.
        assert_eq!(typed_path(abs, None), file);
        assert_eq!(typed_path(&format!("\"{abs}\""), None), file);
        assert_eq!(typed_path(&format!("'{abs}'"), None), file);
        assert_eq!(typed_path(&abs.replace(' ', "\\ "), None), file);
        // Relative: from the log in view's folder.
        assert_eq!(typed_path("a  b.bin", Some(&dir)), file);
        assert_eq!(typed_path("\"a  b.bin\"", Some(&dir)), file);
        // ~ is the home folder.
        if let Some(home) = std::env::var_os("HOME") {
            assert_eq!(typed_path("~/x.bin", None), PathBuf::from(&home).join("x.bin"));
            assert_eq!(typed_path("~", None), PathBuf::from(&home));
        }
        assert_eq!(typed_path("~user/x.bin", None), PathBuf::from("~user/x.bin"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
