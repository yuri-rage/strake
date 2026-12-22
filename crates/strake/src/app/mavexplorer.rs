//! MAVExplorer's commands, typed in the command palette, mapped to Strake's own features:
//! `graph ATT.Roll ATT.DesRoll` opens a real plot, `param RATE*` filters Parameters, and so
//! on. A command without an equivalent says so and names the nearest one. Checked against
//! MAVProxy's MAVExplorer.py (its `command_map`).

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
    ("loadLog", "PATH", "open a log"),
    ("save", "", "save the active plot as a preset"),
    ("help", "", "this list"),
    ("exit", "", "quit"),
    ("condition", "", "no equivalent: see where()"),
    ("set", "", "no equivalent: Preferences"),
    ("reload", "", "no equivalent"),
    ("file", "", "no equivalent"),
    ("locationAnalysis", "", "no equivalent"),
];

/// Commands MAVExplorer has that Strake doesn't, with the nearest thing it has.
fn no_equivalent(name: &str) -> Option<&'static str> {
    Some(match name {
        "condition" => {
            "condition: Strake has no global condition. Wrap a series in where(x, cond), e.g. \
             where(ATT.Roll, GPS.Status >= 3), or set a condition in Rows (dump)"
        }
        "set" => "set: settings are in Preferences and in each pane's own controls",
        "reload" => "reload: presets are read at start; File → Reload tlogs re-reads .tlog files",
        "file" => "file: files embedded in a log aren't listed yet",
        "locationanalysis" => "locationAnalysis: no equivalent (it needs an online geocoder)",
        _ => return None,
    })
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

impl App {
    /// The palette's line for a typed MAVExplorer command: what Enter will do, or why it
    /// can't. `None` when the text doesn't start with one.
    pub(super) fn typed(&mut self, query: &str) -> Option<Entry> {
        let mut words = query.split_whitespace();
        let name = words.next()?.to_ascii_lowercase();
        let args: Vec<&str> = words.collect();
        let rest = args.join(" ");
        let ok = |label: String, cmd: Cmd| Some(Entry::new("MAVExplorer", label, cmd));
        let no = |label: String| Some(Entry::new("MAVExplorer", label, Cmd::Nothing).enabled(false));
        if let Some(why) = no_equivalent(&name) {
            return no(why.to_string());
        }
        match name.as_str() {
            "graph" => {
                if args.is_empty() {
                    return no("graph EXPR…: type the expressions to plot".into());
                }
                if rest.starts_with(':') {
                    return no("graph :N picks MAVExplorer's numbered graphs: use graphs NAME, or Presets".into());
                }
                let log = self.st.current_log().map(|l| l.log.clone());
                if let Err(e) = super::complete::check_spec(log.as_deref(), &rest) {
                    return if self.matching_presets(&rest, false).is_empty() {
                        no(format!("graph: {e}"))
                    } else {
                        no(format!("graph: \"{rest}\" isn't a field; matching presets are below"))
                    };
                }
                ok(format!("graph: plot {rest} in a new plot"), Cmd::Graph(rest))
            }
            "graphs" => {
                if args.is_empty() {
                    return no("graphs NAME: type part of a preset's name".into());
                }
                // As MAVExplorer matches: case-insensitive, spaces as '-'.
                let want = rest.to_lowercase().replace(' ', "-");
                let presets = self.applicable_presets();
                let found = presets.iter().flat_map(|a| a.groups.iter()).find_map(|(g, items)| {
                    items.iter().find(|it| it.name.to_lowercase().replace(' ', "-").contains(&want)).map(|it| (g, it))
                });
                match found {
                    Some((g, it)) => ok(
                        format!("graphs: {g} › {} in a new plot", it.name),
                        Cmd::PresetNewPlot { name: it.name.clone(), spec: it.spec.clone(), spectrum: it.show_spectrum },
                    ),
                    None => no(format!("graphs: no preset for this log matches \"{rest}\"")),
                }
            }
            "param" => {
                let sub = args.first().copied().unwrap_or("");
                let after = || wildcard(&args[1..]);
                match sub {
                    "help" | "show" => ok(
                        format!("param {sub}: Parameters, filtered to {}", after()),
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
            "devid" => ok("devid: Info (it lists the device IDs)".into(), Cmd::ShowPane("Info")),
            "map" => match args.iter().find(|a| a.ends_with(".kml") || a.ends_with(".kmz")) {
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
                if args.first() == Some(&"save") {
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
            "logmessage" => match args.as_slice() {
                ["help", msg, ..] => ok(format!("logmessage help: {msg} in Fields"), Cmd::Find(msg.to_string())),
                ["download", ..] => no("logmessage download: Strake has the message docs built in".into()),
                _ => no("logmessage help MSG: type a message name".into()),
            },
            "loadlog" => {
                let p = rest.trim_matches(|c| c == '"' || c == '\'');
                if p.is_empty() {
                    return no("loadLog PATH: type the log's path".into());
                }
                let path = std::path::PathBuf::from(p);
                if path.exists() {
                    ok(format!("loadLog: open {p}"), Cmd::OpenRecent(path))
                } else {
                    no(format!("loadLog: no file {p}"))
                }
            }
            "save" => ok("save: save the active plot as a preset".into(), Cmd::SavePreset),
            "help" => {
                ok("help: MAVExplorer commands, in Help → Mouse & keys".into(), Cmd::Help(crate::help::Page::Controls))
            }
            "exit" => ok("exit: quit Strake".into(), Cmd::Exit),
            _ => None,
        }
    }
}
