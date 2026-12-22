//! Completions in the command palette: field names, functions and custom series while an
//! expression is typed (after `graph`, or on its own), message names after `dump` and
//! `find`, presets after `graphs`, parameters after `param`, files and folders after
//! `loadLog`. Tab or Enter on a completion
//! puts it in the box; Enter on the typed line runs it.

use super::palette::{Cmd, Entry};
use super::*;
use crate::series_editor::{suggestions, token_at};

/// The most completions listed at once.
const MAX: usize = 12;

/// `query` with its last token replaced by `insert`.
fn replace_last(query: &str, insert: &str) -> String {
    let (start, _) = token_at(query, query.len());
    format!("{}{insert}", &query[..start])
}

/// Text that reads as an expression rather than an action's name: a field reference, a
/// call, or arithmetic.
fn looks_like_expr(q: &str) -> bool {
    q.contains('.') || q.contains('(') || q.chars().any(|c| matches!(c, '+' | '*' | '/' | '<' | '>' | '='))
}

impl App {
    /// Presets for the log whose name or group holds `text`, as MAVExplorer matches (case
    /// aside, spaces as '-'), those named for it first; failing that, with `loose`, those with
    /// its letters in order. Each opens in a new plot.
    pub(super) fn matching_presets(&mut self, text: &str, loose: bool) -> Vec<Entry> {
        let want = text.to_lowercase().replace(' ', "-");
        let fuzzy = crate::util::Fuzzy::new(text);
        let presets = self.applicable_presets();
        let all: Vec<_> = presets
            .iter()
            .flat_map(|a| a.groups.iter())
            .flat_map(|(g, items)| items.iter().map(move |it| (g, it)))
            .collect();
        let holds = |name: &str| name.to_lowercase().replace(' ', "-").contains(&want);
        let either = |g: &str, name: &str| holds(name) || holds(g);
        let exact = !loose || all.iter().any(|(g, it)| either(g, &it.name));
        let mut hits: Vec<_> = all
            .into_iter()
            .filter(|(g, it)| if exact { either(g, &it.name) } else { fuzzy.matches(&format!("{g} {}", it.name)) })
            .collect();
        // Where the text is: at a word's start in the name, then in the group, then inside a
        // word in either ("att": Attitude before Battery). The sort is stable: menu order
        // otherwise.
        let starts_word = |s: &str| {
            let s = s.to_lowercase().replace(' ', "-");
            s.match_indices(&want).any(|(i, _)| i == 0 || !s.as_bytes()[i - 1].is_ascii_alphanumeric())
        };
        hits.sort_by_key(|(g, it)| {
            if starts_word(&it.name) {
                0
            } else if starts_word(g) {
                1
            } else if holds(&it.name) {
                2
            } else {
                3
            }
        });
        hits.into_iter()
            .map(|(g, it)| {
                let cmd =
                    Cmd::PresetNewPlot { name: it.name.clone(), spec: it.spec.clone(), spectrum: it.show_spectrum };
                Entry::new("Preset", format!("{g} › {}", it.name), cmd).detail("in a new plot")
            })
            .collect()
    }

    /// Completions and quick actions for `query`. `front` ones go right after the typed
    /// command, in this order; the rest are ranked with the palette's other entries.
    pub(super) fn completions(&mut self, query: &str) -> (Vec<Entry>, Vec<Entry>) {
        let (mut front, mut ranked) = (Vec::new(), Vec::new());
        let trimmed = query.trim_start();
        let (word, rest) = trimmed.split_once(char::is_whitespace).unwrap_or((trimmed, ""));
        let rest = rest.trim_start();
        let at_end_of_word = !query.ends_with(char::is_whitespace);
        let log = self.st.current_log().map(|l| l.log.clone());
        let log = log.as_deref();
        let (_, token) = token_at(query, query.len());
        match word.to_ascii_lowercase().as_str() {
            "graph" if !rest.is_empty() || !at_end_of_word => {
                // MAVExplorer's graph also takes its named graphs: presets whose name (or
                // group) matches follow the fields, unless the text already plots. Fields
                // leave room for up to four of them.
                let presets = if !rest.is_empty() && check_spec(log, rest).is_err() {
                    self.matching_presets(rest, false)
                } else {
                    Vec::new()
                };
                let fields = MAX - presets.len().min(4);
                for s in suggestions(log, token).into_iter().take(fields) {
                    front.push(suggestion_entry(&replace_last(query, &s.insert), &s));
                }
                let room = MAX - front.len();
                front.extend(presets.into_iter().take(room));
            }
            "dump" | "find" | "logmessage" if !token.is_empty() && token != word => {
                for s in suggestions(log, token).into_iter().filter(|s| s.insert.ends_with('.')) {
                    let name = s.insert.trim_end_matches('.');
                    front.push(complete_entry(&replace_last(query, name), s.label, "message".into()).group("Message"));
                }
            }
            "loadlog" if !rest.is_empty() || !at_end_of_word => {
                let beside = self.log_folder();
                front.extend(path_completions(query, rest, beside.as_deref()));
            }
            "graphs" if !rest.is_empty() => {
                front.extend(self.matching_presets(rest, true).into_iter().take(MAX));
            }
            "param" if !token.is_empty() && token != word && !token.contains('*') => {
                let want = token.to_ascii_uppercase();
                if let Some(log) = log {
                    let mut names: Vec<&String> =
                        log.params.keys().filter(|n| n.contains(&want) && **n != want).collect();
                    names.sort_by_key(|n| (!n.starts_with(&want), n.len()));
                    for n in names.into_iter().take(MAX) {
                        let v = log.params[n].value;
                        front.push(
                            complete_entry(&replace_last(query, n), n.clone(), format!("= {}", v as f32))
                                .group("Parameter"),
                        );
                    }
                }
            }
            _ if super::mavexplorer::is_command(word) => {}
            // No command: a field or an expression on its own.
            _ => {
                let q = query.trim();
                if q.is_empty() {
                    return (front, ranked);
                }
                if looks_like_expr(q) {
                    if check_spec(log, q).is_ok() {
                        front
                            .push(Entry::new("Plot", q.to_string(), Cmd::Graph(q.to_string())).detail("in a new plot"));
                        if self.st.shared.active_plot.is_some() {
                            front.push(
                                Entry::new("Plot", q.to_string(), Cmd::AddToActive(q.to_string()))
                                    .detail("add to the active plot"),
                            );
                        }
                    }
                    for s in suggestions(log, token) {
                        front.push(suggestion_entry(&replace_last(query, &s.insert), &s));
                    }
                } else if !q.contains(char::is_whitespace) && q.len() >= 2 {
                    // A message, field or custom series by name: ranked with the actions, so
                    // "map" still finds the Map, and "roll" finds ATT.Roll.
                    for s in suggestions(log, q).into_iter().filter(|s| !s.insert.ends_with('(')) {
                        let e = if s.insert.ends_with('.') {
                            complete_entry(&s.insert, s.label, "message: Tab for its fields".into()).group("Message")
                        } else {
                            let detail =
                                if s.detail.is_empty() { "Enter, then Enter to plot".into() } else { s.detail };
                            complete_entry(&s.insert, s.label, detail).group("Field")
                        };
                        ranked.push(e);
                    }
                }
            }
        }
        front.truncate(MAX + 2);
        (front, ranked)
    }
}

/// Whether a graph spec would plot: every part parses, and every field it names is in
/// `log` (when there is one). The error says what's wrong.
pub(super) fn check_spec(log: Option<&logcore::Log>, spec: &str) -> Result<(), String> {
    let parts = expr::split_graph_spec(spec);
    if parts.is_empty() {
        return Err("nothing to plot".into());
    }
    for (e, _) in parts {
        // Terrain under the track: a series of its own, not a log field (sampled on request).
        if e.trim() == "DEM.Alt" {
            continue;
        }
        let parsed = crate::custom::parse(&e).map_err(|err| format!("{e}: {err}"))?;
        let Some(log) = log else { continue };
        for (msg, field) in parsed.fields() {
            if !log.table(&msg).is_some_and(|t| t.fields.iter().any(|f| f.name == field)) {
                return Err(format!("no {msg}.{field} in this log"));
            }
        }
    }
    Ok(())
}

/// A completion as listed: the whole field (`ATT.Roll`), a function's signature.
fn shown_name(s: &crate::series_editor::Suggestion) -> String {
    if s.insert.contains('.') && !s.insert.ends_with('.') {
        s.insert.clone()
    } else {
        s.label.clone()
    }
}

/// Files and folders that complete the path being typed after `loadLog`: folders, then
/// logs (and CSV/TSV), whose names start with the last part typed (in any case). A folder
/// completes with its separator, to go on into it.
fn path_completions(query: &str, rest: &str, beside: Option<&std::path::Path>) -> Vec<Entry> {
    let unquoted = rest.trim_start_matches(['"', '\'']);
    // The folder part (up to the last separator) and the start of a name after it.
    let cut = unquoted.rfind(['/', '\\']).map_or(0, |i| i + 1);
    let (dir, start) = unquoted.split_at(cut);
    let start = start.replace("\\ ", " ");
    let dir = if dir.is_empty() {
        beside.map(std::path::Path::to_path_buf).unwrap_or_else(|| std::path::PathBuf::from("."))
    } else {
        super::mavexplorer::typed_path(dir, beside)
    };
    let Ok(read) = std::fs::read_dir(&dir) else { return Vec::new() };
    let want = start.to_lowercase();
    let mut found: Vec<(bool, String)> = read
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let is_dir = e.path().is_dir();
            let log = std::path::Path::new(&name).extension().is_some_and(|x| {
                matches!(x.to_ascii_lowercase().to_str(), Some("bin" | "log" | "tlog" | "csv" | "tsv"))
            });
            let hidden = name.starts_with('.') && !start.starts_with('.');
            (name.to_lowercase().starts_with(&want) && (is_dir || log) && !hidden && name != start)
                .then_some((is_dir, name))
        })
        .collect();
    found.sort_by_key(|(is_dir, name)| (!is_dir, name.to_lowercase()));
    // What's typed stays as typed; only the name after the last separator is replaced.
    let head = &query[..query.len() - (unquoted.len() - cut)];
    found
        .into_iter()
        .take(MAX)
        .map(|(is_dir, name)| {
            let sep = if is_dir { std::path::MAIN_SEPARATOR_STR } else { "" };
            let detail = if is_dir { "folder" } else { "log" };
            complete_entry(&format!("{head}{name}{sep}"), format!("{name}{sep}"), detail.into()).group("File")
        })
        .collect()
}

fn complete_entry(text: &str, label: String, detail: String) -> Entry {
    Entry::new("Complete", label, Cmd::Complete(text.to_string())).detail(detail)
}

/// A completion from `suggestions`, labeled by what it inserts: a message, a function, or a
/// field (or custom series).
fn suggestion_entry(text: &str, s: &crate::series_editor::Suggestion) -> Entry {
    let group = match s.insert.chars().last() {
        Some('.') => "Message",
        Some('(') => "Function",
        _ => "Field",
    };
    complete_entry(text, shown_name(s), s.detail.clone()).group(group)
}
