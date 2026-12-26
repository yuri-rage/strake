//! Exports: KML/KMZ flight path, text log, binary log from text, anonymized binary log,
//! one message's rows as CSV.

use crate::util::{mode_color, write_atomic, Track};
use logcore::vehicle::mav_cmd_name;
use logcore::{Log, PlanKind};
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;

/// A CSV cell: quoted when it holds a comma, quote or line break (strings, arrays).
fn push_csv_cell(line: &mut String, s: &str) {
    if s.contains([',', '"', '\n', '\r']) {
        line.push('"');
        line.push_str(&s.replace('"', "\"\""));
        line.push('"');
    } else {
        line.push_str(s);
    }
}

/// A value in full (shortest round-trip) precision, unlike the display's six decimals: a
/// missing one (NaN) as an empty cell.
fn csv_value(c: &logcore::Column, r: usize) -> String {
    let num = |x: f64| if x.is_nan() { String::new() } else { x.to_string() };
    let c = c.resolved();
    match c {
        logcore::Column::Num(_) | logcore::Column::F32(_) => c.num_at(r).map_or_else(String::new, num),
        logcore::Column::Str(_) => c.display(r),
        logcore::Column::Array { data, width } => {
            let row = data.get(r * width..(r + 1) * width).unwrap_or_default();
            format!("[{}]", row.iter().map(|&x| num(x as f64)).collect::<Vec<_>>().join(", "))
        }
        logcore::Column::Lazy(_) => unreachable!("a resolved column is decoded"),
    }
}

/// How [`write_message_csv`] heads and times its rows.
#[derive(Clone, Copy, Default)]
pub struct CsvStyle {
    /// A first `time` column: the row's time in seconds plus this offset (the plots' timeline).
    pub time_offset: Option<f64>,
    /// Headers with units, as `Alt [m]`.
    pub units: bool,
}

/// Rows `rows` of a message's columns `fields` as CSV, header first. Every column type is
/// written: numbers, text, and arrays (as `[a, b, …]`). With `log`, a CSV file's text
/// columns (read as discrete values) are written as their text again.
pub fn write_message_csv(
    out: &mut impl std::io::Write,
    t: &logcore::MsgTable,
    fields: &[usize],
    rows: impl IntoIterator<Item = usize>,
    style: CsvStyle,
    log: Option<&logcore::Log>,
) -> std::io::Result<()> {
    let fields: Vec<usize> = fields.iter().copied().filter(|&i| i < t.fields.len().min(t.columns.len())).collect();
    // Decoded together: a text log's lines are then split once, not once a column.
    t.decode_columns(&fields);
    let text: Vec<Option<&logcore::EnumTable>> = fields
        .iter()
        .map(|&i| {
            let log = log.filter(|l| l.format == logcore::LogFormat::Csv)?;
            log.enums.get(&(t.base.clone(), t.fields[i].name.clone())).map(|e| &**e)
        })
        .collect();
    let value = |k: usize, i: usize, r: usize| match text[k] {
        Some(e) => t.columns[i].num_at(r).and_then(|v| e.entry(v)).map_or_else(String::new, |v| v.name.clone()),
        None => csv_value(&t.columns[i], r),
    };
    let mut line = String::new();
    let cells = |line: &mut String, it: &mut dyn Iterator<Item = String>| {
        line.clear();
        for (k, c) in it.enumerate() {
            if k > 0 {
                line.push(',');
            }
            push_csv_cell(line, &c);
        }
        line.push('\n');
    };
    let head = fields.iter().map(|&i| {
        let f = &t.fields[i];
        match f.unit.as_deref().filter(|u| style.units && !u.is_empty()) {
            Some(u) => format!("{} [{u}]", f.name),
            None => f.name.clone(),
        }
    });
    cells(&mut line, &mut style.time_offset.map(|_| "time".to_string()).into_iter().chain(head));
    out.write_all(line.as_bytes())?;
    for r in rows {
        // An empty cell for a time that isn't a number, as for values (`csv_value`).
        let time = style.time_offset.map(|off| {
            t.time.get(r).map(|tt| tt + off).filter(|tt| tt.is_finite()).map_or_else(String::new, |tt| tt.to_string())
        });
        cells(&mut line, &mut time.into_iter().chain(fields.iter().enumerate().map(|(k, &i)| value(k, i, r))));
        out.write_all(line.as_bytes())?;
    }
    Ok(())
}

/// Text for an XML element: markup escaped, and control characters XML 1.0 forbids (a
/// corrupt log's text can hold any byte) dropped.
fn esc(s: &str) -> String {
    s.chars()
        .filter(|&c| c >= ' ' || matches!(c, '\t' | '\n' | '\r'))
        .collect::<String>()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Style ids must be XML NCNames: "Mode 16" → "m_Mode_16".
fn style_id(mode: &str) -> String {
    let s: String =
        mode.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect();
    format!("m_{s}")
}

/// MAV_FRAME_GLOBAL (0) and MAV_FRAME_GLOBAL_INT (5) are AMSL; other frames are relative.
fn alt_mode(frame: u32) -> &'static str {
    if matches!(frame, 0 | 5) {
        "absolute"
    } else {
        "relativeToGround"
    }
}

/// KML color is aabbggrr.
fn kml_color(c: egui::Color32) -> String {
    format!("ff{:02x}{:02x}{:02x}", c.b(), c.g(), c.r())
}

/// KML document with the track split by flight mode, the mission, and arming/error events.
pub fn kml(log: &Log, track: &Track, name: &str, names: &crate::discrete::LogEnums) -> String {
    let mut s = String::new();
    let _ = writeln!(s, r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    let _ = writeln!(s, r#"<kml xmlns="http://www.opengis.net/kml/2.2"><Document><name>{}</name>"#, esc(name));
    let _ = writeln!(
        s,
        "<description>{} {} — {:.0} s</description>",
        log.vehicle.label(),
        esc(log.firmware.as_deref().unwrap_or("")),
        log.duration()
    );
    let mut modes: Vec<&str> = log.modes.iter().map(|m| m.name.as_str()).chain(["UNKNOWN"]).collect();
    modes.sort();
    modes.dedup(); // a log can have a mode named UNKNOWN: one style each
    for m in &modes {
        let _ = writeln!(
            s,
            r#"<Style id="{}"><LineStyle><color>{}</color><width>3</width></LineStyle><PolyStyle><color>40{}</color></PolyStyle></Style>"#,
            style_id(m),
            kml_color(mode_color(m, true)),
            &kml_color(mode_color(m, true))[2..]
        );
    }
    s.push_str(r#"<Style id="fence"><LineStyle><color>ff4646eb</color><width>2</width></LineStyle></Style>"#);
    s.push_str(r#"<Style id="photo"><IconStyle><scale>0.6</scale><Icon><href>http://maps.google.com/mapfiles/kml/shapes/camera.png</href></Icon></IconStyle><LabelStyle><scale>0</scale></LabelStyle></Style>"#);
    s.push_str(r#"<Style id="wp"><IconStyle><scale>0.8</scale><Icon><href>http://maps.google.com/mapfiles/kml/paddle/wht-circle.png</href></Icon></IconStyle><LineStyle><color>ccffffff</color><width>2</width></LineStyle></Style>"#);
    s.push('\n');

    // Track, one placemark per mode segment.
    s.push_str("<Folder><name>Flight path</name>\n");
    if !track.is_empty() {
        let mut seg_start = 0;
        let mode_at = |t: f64| log.mode_at(t).map(|m| m.name.as_str()).unwrap_or("UNKNOWN");
        // The current segment's mode, looked up once rather than at every point.
        let mut m = mode_at(track.t[0]);
        for i in 1..=track.t.len() {
            let end = i == track.t.len();
            let next = if end { m } else { mode_at(track.t[i]) };
            if end || next != m {
                let last = if end { i - 1 } else { i }; // overlap one point so segments join
                let _ = write!(
                    s,
                    "<Placemark><name>{} {:.1}–{:.1} s</name><styleUrl>#{}</styleUrl><LineString><extrude>1</extrude><tessellate>1</tessellate><altitudeMode>absolute</altitudeMode><coordinates>",
                    esc(m),
                    track.t[seg_start],
                    track.t[last],
                    style_id(m)
                );
                for k in seg_start..=last {
                    let _ = write!(s, "{:.7},{:.7},{:.2} ", track.lon[k], track.lat[k], track.alt[k]);
                }
                s.push_str("</coordinates></LineString></Placemark>\n");
                seg_start = i;
                m = next;
            }
        }
    }
    s.push_str("</Folder>\n");

    // Missions: one folder per version; only the last is shown when the file opens.
    let n = log.plans.get(PlanKind::Mission).len();
    for (k, mission) in log.plans.get(PlanKind::Mission).iter().enumerate() {
        // Every item with a position is a placemark; the path joins navigation items only.
        let placed: Vec<_> = mission.items.iter().filter(|m| m.has_position()).collect();
        let nav: Vec<_> = placed.iter().filter(|m| m.is_nav()).collect();
        if placed.is_empty() {
            continue;
        }
        let title = if n == 1 {
            "Mission".to_string()
        } else {
            format!("Mission {} of {n} (from {})", k + 1, crate::util::fmt_time(mission.time))
        };
        let vis = if k + 1 == n { 1 } else { 0 };
        let _ = writeln!(s, "<Folder><name>{title}</name><visibility>{vis}</visibility>");
        for m in &placed {
            let mode = alt_mode(m.frame);
            let _ = writeln!(
                s,
                "<Placemark><name>{} {}</name><visibility>{vis}</visibility><styleUrl>#wp</styleUrl><Point><altitudeMode>{mode}</altitudeMode><coordinates>{:.7},{:.7},{:.2}</coordinates></Point></Placemark>",
                m.seq,
                mav_cmd_name(m.cmd),
                m.lon,
                m.lat,
                finite_or_zero(m.alt)
            );
        }
        // One LineString has one altitude mode: absolute only if every waypoint is absolute.
        // Otherwise absolute items (home, usually) are drawn relative to home's altitude, not
        // at their height above sea level over the ground.
        if nav.len() >= 2 {
            let all_abs = nav.iter().all(|m| alt_mode(m.frame) == "absolute");
            let path_mode = if all_abs { "absolute" } else { "relativeToGround" };
            let home_alt = mission
                .items
                .iter()
                .find(|m| m.seq == 0 && alt_mode(m.frame) == "absolute" && m.alt.is_finite())
                .map_or(0.0, |m| m.alt);
            let _ = write!(s, "<Placemark><name>Mission path</name><visibility>{vis}</visibility><styleUrl>#wp</styleUrl><LineString><tessellate>1</tessellate><altitudeMode>{path_mode}</altitudeMode><coordinates>");
            for m in &nav {
                let alt = if !all_abs && alt_mode(m.frame) == "absolute" { (m.alt - home_alt).max(0.0) } else { m.alt };
                let alt = finite_or_zero(alt);
                let _ = write!(s, "{:.7},{:.7},{:.2} ", m.lon, m.lat, alt);
            }
            s.push_str("</coordinates></LineString></Placemark>\n");
        }
        s.push_str("</Folder>\n");
    }

    // Fences and rally points: one folder per version, the last one shown.
    for kind in [PlanKind::Fence, PlanKind::Rally] {
        let versions = log.plans.get(kind);
        let n = versions.len();
        for (k, v) in versions.iter().enumerate() {
            let title = if n == 1 {
                kind.label().to_string()
            } else {
                format!("{} {} of {n} (from {})", kind.label(), k + 1, crate::util::fmt_time(v.time))
            };
            let vis = if k + 1 == n { 1 } else { 0 };
            let _ = writeln!(s, "<Folder><name>{title}</name><visibility>{vis}</visibility>");
            match kind {
                PlanKind::Rally => {
                    for (r, m) in v.items.iter().filter(|m| m.has_position()).enumerate() {
                        let _ = writeln!(
                            s,
                            "<Placemark><name>Rally {}</name><visibility>{vis}</visibility><Point><altitudeMode>{}</altitudeMode><coordinates>{:.7},{:.7},{:.2}</coordinates></Point></Placemark>",
                            r + 1,
                            alt_mode(m.frame),
                            m.lon,
                            m.lat,
                            finite_or_zero(m.alt)
                        );
                    }
                }
                _ => {
                    for m in v
                        .items
                        .iter()
                        .filter(|m| m.cmd == logcore::mission::cmd::FENCE_RETURN_POINT && m.has_position())
                    {
                        let _ = writeln!(
                            s,
                            "<Placemark><name>Fence return point</name><visibility>{vis}</visibility><Point><altitudeMode>clampToGround</altitudeMode><coordinates>{:.7},{:.7},0</coordinates></Point></Placemark>",
                            m.lon, m.lat
                        );
                    }
                    for (name, ring) in fence_rings(&v.items) {
                        let _ = write!(
                            s,
                            "<Placemark><name>{name}</name><visibility>{vis}</visibility><styleUrl>#fence</styleUrl><LineString><tessellate>1</tessellate><altitudeMode>clampToGround</altitudeMode><coordinates>"
                        );
                        for (la, lo) in ring {
                            let _ = write!(s, "{lo:.7},{la:.7},0 ");
                        }
                        s.push_str("</coordinates></LineString></Placemark>\n");
                    }
                }
            }
            s.push_str("</Folder>\n");
        }
    }

    // Events at their positions
    if !track.is_empty() && !log.events.is_empty() {
        s.push_str("<Folder><name>Events</name>\n");
        for e in &log.events {
            if let Some((la, lo, al)) = track.at(e.time) {
                let _ = writeln!(
                    s,
                    "<Placemark><name>{}</name><description>t={:.2} s</description><Point><altitudeMode>absolute</altitudeMode><coordinates>{lo:.7},{la:.7},{al:.2}</coordinates></Point></Placemark>",
                    esc(&names.event_desc(log, e)),
                    e.time
                );
            }
        }
        s.push_str("</Folder>\n");
    }
    // Camera events
    let shots = crate::camera::shots(log);
    if !shots.is_empty() {
        s.push_str("<Folder><name>Photos</name>\n");
        for c in &shots {
            let name = c.img.map_or_else(|| c.source.clone(), |i| format!("{} {i}", c.source));
            // Without a logged altitude, on the ground.
            let (mode, alt) = if c.alt.is_finite() { ("absolute", c.alt) } else { ("clampToGround", 0.0) };
            let _ = writeln!(
                s,
                "<Placemark><name>{}</name><description>{} · t={:.2} s</description><styleUrl>#photo</styleUrl><Point><altitudeMode>{mode}</altitudeMode><coordinates>{:.7},{:.7},{alt:.2}</coordinates></Point></Placemark>",
                esc(&name),
                esc(&c.describe()),
                c.t,
                c.lon,
                c.lat
            );
        }
        s.push_str("</Folder>\n");
    }
    s.push_str("</Document></kml>\n");
    s
}

pub fn kmz(log: &Log, track: &Track, name: &str, names: &crate::discrete::LogEnums) -> anyhow::Result<Vec<u8>> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        z.start_file("doc.kml", opts)?;
        z.write_all(kml(log, track, name, names).as_bytes())?;
        z.finish()?;
    }
    Ok(buf.into_inner())
}

/// Write KML or KMZ depending on the output extension.
pub fn write_kml(log: &Log, track: &Track, out: &Path, names: &crate::discrete::LogEnums) -> anyhow::Result<()> {
    write_kml_as(log, track, out, out.extension().is_some_and(|e| e.eq_ignore_ascii_case("kmz")), names)
}

/// Write KMZ (zipped) or plain KML, whatever the file is called.
pub fn write_kml_as(
    log: &Log,
    track: &Track,
    out: &Path,
    zipped: bool,
    names: &crate::discrete::LogEnums,
) -> anyhow::Result<()> {
    anyhow::ensure!(!track.is_empty(), "log has no position data");
    let name = log
        .path
        .as_ref()
        .and_then(|p| p.file_name())
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "flight".into());
    if let Some(input) = &log.path {
        not_over_input(input, out)?;
    }
    if zipped {
        write_atomic(out, &kmz(log, track, &name, names)?)?;
    } else {
        write_atomic(out, kml(log, track, &name, names).as_bytes())?;
    }
    Ok(())
}

/// Refuse to write an export over the log it is made from, however its path is written: the
/// log can't be made again.
pub(crate) fn not_over_input(input: &Path, out: &Path) -> anyhow::Result<()> {
    anyhow::ensure!(!same_file(input, out), "choose another name: that would replace the log itself");
    Ok(())
}

/// Whether two paths lead to the same file, however they are written (links followed).
pub(crate) fn same_file(a: &Path, b: &Path) -> bool {
    a.canonicalize().ok().zip(b.canonicalize().ok()).is_some_and(|(a, b)| a == b)
}

pub fn bin_to_text_file(input: &Path, out: &Path) -> anyhow::Result<()> {
    not_over_input(input, out)?;
    crate::util::write_atomic_with(out, |w| {
        dataflash::with_file(input, &Default::default(), |data| {
            let n = dataflash::bin_to_text_to(data, w)?;
            anyhow::ensure!(n > 0, "no DataFlash records in {}: not a .bin log?", input.display());
            Ok(())
        })
    })
}

/// A .bin or .tlog log as a MATLAB MAT-file, in the layout Mission Planner writes
/// (`docs/exports.md`). Returns what it holds, in a few words.
pub fn mat_file(input: &Path, out: &Path, dialect: &tlog::Dialect) -> anyhow::Result<String> {
    not_over_input(input, out)?;
    let is_tlog = input.extension().is_some_and(|e| e.eq_ignore_ascii_case("tlog"));
    let mut summary = String::new();
    crate::util::write_atomic_with(out, |w| {
        dataflash::with_file(input, &Default::default(), |data| -> anyhow::Result<()> {
            if is_tlog {
                let tz = jiff::tz::TimeZone::try_system().unwrap_or(jiff::tz::TimeZone::UTC);
                let offset = |t: i64| jiff::Timestamp::from_second(t).map_or(0, |ts| tz.to_offset(ts).seconds() as i64);
                let r = tlog::tlog_to_mat_to(data, dialect, offset, w)?;
                summary = format!("{} messages, {} variables", r.messages, r.variables);
            } else {
                let r = dataflash::bin_to_mat_to(data, w)?;
                anyhow::ensure!(r.records > 0, "no DataFlash records in {}: not a .bin log?", input.display());
                summary = format!("{} records, {} variables", r.records, r.variables);
            }
            Ok(())
        })
    })?;
    Ok(summary)
}

/// Returns the number of unparseable lines skipped.
pub fn text_to_bin_file(input: &Path, out: &Path) -> anyhow::Result<usize> {
    not_over_input(input, out)?;
    let text = String::from_utf8_lossy(&std::fs::read(input)?).into_owned();
    let (bin, bad) = dataflash::text_to_bin(&text)?;
    write_atomic(out, &bin)?;
    Ok(bad)
}

/// Notes to write into an exported log. With none, the export holds nothing of Strake's
/// (notes the input carried are removed).
#[derive(Clone, Debug, Default)]
pub struct ExportNotes {
    pub key: Option<crate::notes::FlightKey>,
    pub notes: Vec<crate::notes::Note>,
}

impl ExportNotes {
    /// Write the log in the file `bin` to `out` with these notes embedded (and no others),
    /// never holding it in memory whole; a word on them added to `summary`.
    fn write_file(&self, bin: &Path, out: &Path, summary: &mut String) -> anyhow::Result<()> {
        let (key, notes) = self.embedded();
        crate::util::write_atomic_with(out, |w| -> anyhow::Result<()> {
            Ok(dataflash::notes::embed_file(bin, key.as_ref(), &notes, w)?)
        })?;
        self.describe(summary);
        Ok(())
    }

    fn embedded(&self) -> (Option<dataflash::notes::EmbeddedKey>, Vec<dataflash::notes::EmbeddedNote>) {
        (self.key.map(|k| k.embedded()), self.notes.iter().map(crate::notes::Note::embedded).collect())
    }

    fn describe(&self, summary: &mut String) {
        match self.notes.len() {
            0 => {}
            1 => summary.push_str("; with 1 note"),
            n => {
                let _ = write!(summary, "; with {n} notes");
            }
        }
    }
}

/// A copy of the binary log `input` in `out`, with `notes` written into it (and no others):
/// every other byte as it was. Returns a summary.
pub fn notes_copy_file(input: &Path, out: &Path, notes: &ExportNotes) -> anyhow::Result<String> {
    not_over_input(input, out)?;
    let mut head = [0u8; 2];
    let binary = std::io::Read::read_exact(&mut std::fs::File::open(input)?, &mut head).is_ok() && head == [0xA3, 0x95];
    anyhow::ensure!(binary, "only a DataFlash .bin log can hold notes (a .tlog's go in a .notes.json file beside it)");
    let mut s = String::new();
    notes.write_file(input, out, &mut s)?;
    Ok(s.trim_start_matches("; ").to_string())
}

/// Write an anonymized copy of a binary log to a random location. The offsets are
/// generated here, used once and dropped. Leading or embedded corrupt bytes are fine:
/// only records the scanner recognizes are written out, so nothing unparsed is copied.
/// Anonymize `input` into `out`; with no `out`, only report what would change.
/// `notes` are written into it (none: any the input carried are removed).
pub fn anonymize_file(
    input: &Path,
    out: Option<&Path>,
    notes: &ExportNotes,
) -> anyhow::Result<(dataflash::AnonymizeReport, String)> {
    if let Some(out) = out {
        not_over_input(input, out)?;
    }
    let mut s = String::new();
    let rep = match out {
        Some(out) => anonymize_with_notes(input, out, notes, &mut s)?,
        None => anonymize_to(input, &mut std::io::sink())?,
    };
    Ok((rep, s))
}

/// The log in the file `input`, moved to a random place, written to `w` as it is made.
fn anonymize_to(input: &Path, w: &mut impl std::io::Write) -> anyhow::Result<dataflash::AnonymizeReport> {
    let (origin, alt) = dataflash::random_origin();
    dataflash::with_file(input, &Default::default(), |data| Ok(dataflash::anonymize_to(data, origin, alt, w)?))
}

/// An anonymized copy of `input` in `out` with `notes`, by way of a file when there are any:
/// they are put in on a second reading. (Those the input carried are left out already.)
fn anonymize_with_notes(
    input: &Path,
    out: &Path,
    notes: &ExportNotes,
    summary: &mut String,
) -> anyhow::Result<dataflash::AnonymizeReport> {
    if notes.notes.is_empty() {
        return crate::util::write_atomic_with(out, |w| anonymize_to(input, w));
    }
    let step = crate::util::Scratch::beside(out);
    let rep = step.write(|w| anonymize_to(input, w))?;
    notes.write_file(step.path(), out, summary)?;
    Ok(rep)
}

/// The records of `input` in `t0..=t1` (log time, seconds) and their context, as a binary
/// log in `out`, anonymized if asked, with `notes` written into it. Returns a summary.
pub fn slice_file(
    input: &Path,
    out: &Path,
    t0: f64,
    t1: f64,
    anonymize: bool,
    notes: &ExportNotes,
) -> anyhow::Result<String> {
    not_over_input(input, out)?;
    // Written as it is made, to be read again for the notes: a long range of a large log is
    // large too.
    let step = crate::util::Scratch::beside(out);
    let rep =
        step.write(|w| dataflash::with_file(input, &Default::default(), |data| dataflash::slice_to(data, t0, t1, w)))?;
    anyhow::ensure!(rep.in_range > 0, "no records between {t0:.1} s and {t1:.1} s");
    let mut s = format!(
        "{:.1}–{:.1} s: {} records, {} more for context (formats, parameters, plans, state at the start)",
        t0, t1, rep.in_range, rep.context
    );
    if anonymize {
        let mut with = String::new();
        let r = anonymize_with_notes(step.path(), out, notes, &mut with)?;
        let _ = write!(s, "; anonymized: {}{with}", describe_report(&r));
    } else {
        notes.write_file(step.path(), out, &mut s)?;
    }
    Ok(s)
}

/// The MAVLink frames of `input` in `t0..=t1` (log time, seconds) and prior context, as a
/// `.tlog` in `out`, and `notes` (if any) in a sidecar file beside it. Returns a summary.
pub fn slice_tlog_file(
    input: &Path,
    out: &Path,
    dialect: &tlog::Dialect,
    t0: f64,
    t1: f64,
    notes: &ExportNotes,
) -> anyhow::Result<String> {
    not_over_input(input, out)?;
    let (sliced, rep) = dataflash::with_file(input, &Default::default(), |data| -> anyhow::Result<_> {
        Ok(tlog::slice(data, dialect, t0, t1)?)
    })?;
    anyhow::ensure!(rep.in_range > 0, "no frames between {t0:.1} s and {t1:.1} s");
    write_atomic(out, &sliced)?;
    let mut s = format!(
        "{t0:.1}–{t1:.1} s: {} frames, {} more for context (parameters, plans, state at the start)",
        rep.in_range, rep.context
    );
    if let (Some(key), false) = (&notes.key, notes.notes.is_empty()) {
        let side = crate::notes::sidecar_path(out);
        crate::notes::write_sidecar(&side, key, &notes.notes)?;
        notes.describe(&mut s);
        let _ = write!(s, " in {}", side.file_name().unwrap_or_default().to_string_lossy());
    }
    Ok(s)
}

/// First and last time (log time, seconds) where `cond` evaluates true (non-zero, non-NaN).
pub fn condition_span(log: &logcore::Log, cond: &str) -> anyhow::Result<(f64, f64)> {
    let s = expr::eval_str(log, cond).map_err(|e| anyhow::anyhow!("condition: {e}"))?;
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for (&t, &v) in s.time.iter().zip(&s.values) {
        if t.is_finite() && v != 0.0 && !v.is_nan() {
            lo = lo.min(t);
            hi = hi.max(t);
        }
    }
    anyhow::ensure!(lo <= hi, "no samples match `{cond}`");
    Ok((lo, hi))
}

/// Every field and parameter [`dataflash::anonymize`] changes or removes, one kind per line.
pub fn list_report_fields(r: &dataflash::AnonymizeReport) -> String {
    let mut s = String::new();
    let mut line = |label: &str, v: &[String]| {
        if !v.is_empty() {
            let _ = writeln!(s, "{label}: {}", v.join(", "));
        }
    };
    line("moved", &r.moved_fields);
    line("zeroed", &r.zeroed_fields);
    line("parameters", &r.params_changed);
    line("identifiers cleared", &r.ids_cleared);
    line("removed", &r.dropped_types);
    s
}

pub fn describe_report(r: &dataflash::AnonymizeReport) -> String {
    let mut s =
        format!("{} records with positions moved, {} altitudes shifted", r.positions_moved, r.altitudes_shifted);
    if !r.params_changed.is_empty() {
        let _ = write!(s, ", params changed: {}", r.params_changed.join(", "));
    }
    if !r.zeroed_fields.is_empty() {
        let _ = write!(s, ", unrecognized coordinate fields zeroed: {}", r.zeroed_fields.join(", "));
    }
    if !r.ids_cleared.is_empty() {
        let _ = write!(s, ", identifiers cleared: {}", r.ids_cleared.join(", "));
    }
    if r.records_dropped > 0 {
        let _ = write!(s, ", {} records removed ({})", r.records_dropped, r.dropped_types.join(", "));
    }
    s
}

/// KML coordinates must be numbers: an unknown altitude is written as 0.
fn finite_or_zero(v: f64) -> f64 {
    if v.is_finite() {
        v
    } else {
        0.0
    }
}

/// A mission (or fence or rally list, with MAVLink's fence/rally commands) as a
/// "QGC WPL 110" waypoint file, the format Mission Planner, QGroundControl and MAVProxy
/// use for missions.
pub fn waypoints(m: &logcore::Mission) -> String {
    let mut s = String::from("QGC WPL 110\n");
    // Numbered 0, 1, 2, … as loaders expect, even if the log skipped an entry.
    for (seq, it) in m.items.iter().enumerate() {
        let _ = writeln!(
            s,
            "{}\t{}\t{}\t{}\t{:.8}\t{:.8}\t{:.8}\t{:.8}\t{:.8}\t{:.8}\t{:.6}\t1",
            seq,
            u8::from(seq == 0),
            it.frame,
            it.cmd,
            it.params[0],
            it.params[1],
            it.params[2],
            it.params[3],
            it.lat,
            it.lon,
            it.alt
        );
    }
    s
}

/// File name for version `k` (from 0) of a mission, fence or rally list of a log named
/// `stem`: `flight-mission2.waypoints`, or `flight-fence.waypoints` when there is one.
pub fn plan_file_name(log: &Log, stem: &str, kind: PlanKind, k: usize) -> String {
    let n = if log.plans.get(kind).len() > 1 { (k + 1).to_string() } else { String::new() };
    format!("{stem}-{}{n}.waypoints", kind.slug())
}

/// Write the chosen versions as waypoint files: to `dest` itself when it is one version
/// and `dest` is not a directory, otherwise into the directory `dest`.
pub fn write_plans(
    log: &Log,
    which: &[(PlanKind, usize)],
    dest: &Path,
    stem: &str,
) -> anyhow::Result<Vec<std::path::PathBuf>> {
    anyhow::ensure!(!which.is_empty(), "nothing chosen");
    let mut written = Vec::new();
    for &(kind, k) in which {
        let m = log.plans.get(kind).get(k).ok_or_else(|| anyhow::anyhow!("no {} {}", kind.slug(), k + 1))?;
        let path = if which.len() == 1 && !dest.is_dir() {
            dest.to_path_buf()
        } else {
            dest.join(plan_file_name(log, stem, kind, k))
        };
        if let Some(input) = &log.path {
            not_over_input(input, &path)?;
        }
        write_atomic(&path, waypoints(m).as_bytes())?;
        written.push(path);
    }
    Ok(written)
}

/// Fence areas as closed rings of (lat, lon): polygons as given, circles as 48-gons.
fn fence_rings(items: &[logcore::MissionItem]) -> Vec<(String, Vec<(f64, f64)>)> {
    use logcore::mission::cmd;
    let mut out = Vec::new();
    let mut i = 0;
    while i < items.len() {
        let m = &items[i];
        match m.cmd {
            cmd::FENCE_POLYGON_INCLUSION | cmd::FENCE_POLYGON_EXCLUSION => {
                let count = (m.params[0] as usize).max(1);
                let mut ring: Vec<(f64, f64)> =
                    items[i..].iter().take(count).take_while(|v| v.cmd == m.cmd).map(|v| (v.lat, v.lon)).collect();
                i += ring.len().max(1);
                // A ring with a vertex that isn't a position can't be drawn.
                if ring.iter().any(|&(la, lo)| !(la.is_finite() && lo.is_finite())) {
                    continue;
                }
                if let Some(&first) = ring.first() {
                    ring.push(first);
                }
                let what =
                    if m.cmd == cmd::FENCE_POLYGON_INCLUSION { "Inclusion polygon" } else { "Exclusion polygon" };
                out.push((what.to_string(), ring));
            }
            cmd::FENCE_CIRCLE_INCLUSION | cmd::FENCE_CIRCLE_EXCLUSION => {
                i += 1;
                let r = m.params[0];
                if !(r.is_finite() && r > 0.0 && m.has_position()) {
                    continue; // no circle to draw
                }
                let (dlat, dlon) = (r / 111_320.0, r / (111_320.0 * m.lat.to_radians().cos().max(1e-6)));
                let ring = (0..=48)
                    .map(|k| {
                        let a = k as f64 / 48.0 * std::f64::consts::TAU;
                        (m.lat + dlat * a.cos(), m.lon + dlon * a.sin())
                    })
                    .collect();
                let what = if m.cmd == cmd::FENCE_CIRCLE_INCLUSION { "Inclusion circle" } else { "Exclusion circle" };
                out.push((format!("{what} ({r:.0} m)"), ring));
            }
            _ => i += 1,
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use logcore::{Mission, MissionItem};

    fn item(seq: u32, cmd: u32, lat: f64) -> MissionItem {
        MissionItem { seq, cmd, params: [1.5, 0.0, 0.0, 0.0], lat, lon: 149.165, alt: 100.0, frame: 3 }
    }

    #[test]
    fn message_csv_writes_every_column_type() {
        use logcore::{Column, FieldMeta, MsgTable};
        let fm = |n: &str, u: Option<&str>| FieldMeta { name: n.into(), unit: u.map(Into::into), ..Default::default() };
        let t = MsgTable {
            name: "X".into(),
            base: "X".into(),
            instance: None,
            fields: vec![fm("Lat", Some("deglatitude")), fm("Name", None), fm("Arr", None)],
            columns: vec![
                Column::Num(vec![33.0890641, f64::NAN, 5.0]),
                Column::Str(vec!["a,b".into(), "q\"x".into(), "c".into()]),
                Column::Array { data: vec![1.0, 2.5, 3.0, 4.0, 5.0, 6.0], width: 2 },
            ],
            time: vec![1.0, 2.0, 3.0],
        };
        let mut out = Vec::new();
        let style = CsvStyle { time_offset: Some(10.0), units: true };
        write_message_csv(&mut out, &t, &[0, 1, 2], [0, 1], style, None).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "time,Lat [deglatitude],Name,Arr\n11,33.0890641,\"a,b\",\"[1, 2.5]\"\n12,,\"q\"\"x\",\"[3, 4]\"\n"
        );
        let mut out = Vec::new();
        write_message_csv(&mut out, &t, &[1, 9], [2], CsvStyle::default(), None).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "Name\nc\n", "a missing column is left out");
    }

    #[test]
    fn waypoint_file_format() {
        let m = Mission { time: 0.0, items: vec![item(0, 16, -35.363262), item(1, 22, 0.0)] };
        let s = waypoints(&m);
        let lines: Vec<&str> = s.lines().collect();
        assert_eq!(lines[0], "QGC WPL 110");
        let f: Vec<&str> = lines[1].split('\t').collect();
        assert_eq!(f.len(), 12);
        assert_eq!(&f[..4], ["0", "1", "3", "16"]);
        assert_eq!(f[8], "-35.36326200");
        assert_eq!(f[11], "1");
        assert_eq!(lines[2].split('\t').nth(1), Some("0"), "only item 0 is current");
        // Renumbered from 0 even when the log skipped an entry.
        let gap = Mission { time: 0.0, items: vec![item(0, 16, -35.0), item(2, 16, -35.1)] };
        assert_eq!(waypoints(&gap).lines().nth(2).unwrap().split('\t').next(), Some("1"));
    }

    #[test]
    fn kmz_holds_the_kml_and_the_extension_picks_the_format() {
        use std::io::Read;
        let log = Log::new(logcore::LogFormat::DataFlashBin);
        let track = Track {
            t: vec![0.0, 1.0],
            lat: vec![-35.36, -35.361],
            lon: vec![149.16, 149.161],
            alt: vec![584.0, 590.0],
            source: "POS".into(),
            ..Default::default()
        };
        let names = crate::discrete::LogEnums::bundled();
        let zipped = kmz(&log, &track, "flight", &names).unwrap();
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(&zipped)).unwrap();
        assert_eq!(z.len(), 1);
        let mut doc = String::new();
        z.by_name("doc.kml").expect("Google Earth reads doc.kml").read_to_string(&mut doc).unwrap();
        assert_eq!(doc, kml(&log, &track, "flight", &names));
        assert!(doc.contains("149.161"), "the track is in it");

        let dir = std::env::temp_dir().join(format!("strake-kmz-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        write_kml(&log, &track, &dir.join("a.KMZ"), &names).unwrap();
        write_kml(&log, &track, &dir.join("a.kml"), &names).unwrap();
        assert!(std::fs::read(dir.join("a.KMZ")).unwrap().starts_with(b"PK"), "zipped");
        assert!(std::fs::read(dir.join("a.kml")).unwrap().starts_with(b"<?xml"), "plain");
        let empty = write_kml(&log, &Track::default(), &dir.join("b.kml"), &names);
        assert!(empty.is_err() && !dir.join("b.kml").exists(), "no track, no file");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Slices to one file at once each keep their own first step: every one succeeds, and the
    /// file is always one of them whole.
    #[test]
    fn slices_to_one_file_at_once() {
        let dir = std::env::temp_dir().join(format!("strake-slices-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../testdata/logs/rover.bin"));
        let t0 = crate::load::load(log, tlog::Dialect::bundled()).unwrap().t_min;
        let slice = |name: &str, t1: f64| slice_file(log, &dir.join(name), t0, t1, false, &Default::default());
        let ends = [5.0, 10.0, 15.0, 20.0].map(|s| t0 + s);
        let whole = ends.map(|t1| {
            slice("one.bin", t1).unwrap();
            std::fs::read(dir.join("one.bin")).unwrap()
        });
        std::fs::remove_file(dir.join("one.bin")).unwrap();
        std::thread::scope(|s| {
            for t1 in ends {
                let slice = &slice;
                s.spawn(move || (0..10).for_each(|_| drop(slice("out.bin", t1).unwrap())));
            }
        });
        assert!(whole.contains(&std::fs::read(dir.join("out.bin")).unwrap()));
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, ["out.bin"], "no temporary files left");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every export of a file refuses to replace the log it reads, however the path is
    /// written, and leaves it as it was.
    #[test]
    fn exports_never_replace_their_log() {
        let dir = std::env::temp_dir().join(format!("strake-over-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let logs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/logs");
        let copy = |name: &str| {
            let p = dir.join(name);
            std::fs::copy(logs.join(name), &p).unwrap();
            // The same file by another path.
            (p, dir.join("sub/..").join(name))
        };
        let none = ExportNotes::default();
        let (bin, bin2) = copy("rover.bin");
        let before = std::fs::read(&bin).unwrap();
        let log = crate::load::load(&bin, tlog::Dialect::bundled()).unwrap();
        let track = Track::from_log(&log);
        let names = crate::discrete::LogEnums::bundled();
        let refused = [
            bin_to_text_file(&bin, &bin2).err(),
            text_to_bin_file(&bin, &bin2).err(),
            anonymize_file(&bin, Some(&bin2), &none).err(),
            slice_file(&bin, &bin2, 0.0, 1e9, false, &none).err(),
            notes_copy_file(&bin, &bin2, &none).err(),
            write_kml(&log, &track, &bin2, &names).err(),
            write_plans(&log, &[(PlanKind::Mission, 0)], &bin2, "rover").err(),
        ];
        for (k, e) in refused.iter().enumerate() {
            let e = e.as_ref().unwrap_or_else(|| panic!("export {k} wrote over its log")).to_string();
            assert!(e.contains("replace the log itself"), "export {k}: {e}");
        }
        assert!(std::fs::read(&bin).unwrap() == before, "the log is as it was");

        let (tl, tl2) = copy("rover.tlog");
        let before = std::fs::read(&tl).unwrap();
        let e = slice_tlog_file(&tl, &tl2, tlog::Dialect::bundled(), 0.0, 1e9, &none).unwrap_err().to_string();
        assert!(e.contains("replace the log itself"), "{e}");
        assert!(std::fs::read(&tl).unwrap() == before);
        // Another name, and replacing another file, are fine.
        let out = dir.join("out.bin");
        for _ in 0..2 {
            slice_file(&bin, &out, 0.0, 1e9, false, &none).unwrap();
        }
        assert!(out.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn kml_mixed_frames_and_control_characters() {
        let mut log = Log::new(logcore::LogFormat::DataFlashBin);
        let home = MissionItem { alt: 584.0, frame: 0, ..item(0, 16, -35.36) };
        log.plans.set(PlanKind::Mission, vec![Mission { time: 1.0, items: vec![home, item(1, 16, -35.361)] }]);
        let k = kml(&log, &Track::default(), "a\u{1}b<c>", &crate::discrete::LogEnums::bundled());
        let path = k.split("<name>Mission path</name>").nth(1).unwrap();
        assert!(path.contains("relativeToGround"));
        assert!(path.contains(",0.00 ") && path.contains(",100.00 "), "home drawn at home, not 584 m up: {path}");
        assert!(k.contains("ab&lt;c&gt;") && !k.contains('\u{1}'));
    }

    #[test]
    fn plans_to_files_and_kml() {
        let mut log = Log::new(logcore::LogFormat::DataFlashBin);
        let v = |t: f64, n: u32| Mission {
            time: t,
            items: (0..n).map(|k| item(k, 16, -35.36 - k as f64 * 0.001)).collect(),
        };
        log.plans.set(PlanKind::Mission, vec![v(10.0, 3), v(200.0, 2)]);
        let fence = (0..3)
            .map(|k| MissionItem {
                cmd: logcore::mission::cmd::FENCE_POLYGON_INCLUSION,
                params: [3.0, 0.0, 0.0, 0.0],
                ..item(k, 0, -35.36 - k as f64 * 0.01)
            })
            .collect();
        log.plans.set(PlanKind::Fence, vec![Mission { time: 5.0, items: fence }]);
        assert_eq!(plan_file_name(&log, "f", PlanKind::Mission, 1), "f-mission2.waypoints");
        assert_eq!(plan_file_name(&log, "f", PlanKind::Fence, 0), "f-fence.waypoints");

        let dir = std::env::temp_dir().join(format!("strake-plans-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let files = write_plans(&log, &[(PlanKind::Mission, 0), (PlanKind::Fence, 0)], &dir, "f").unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(std::fs::read_to_string(&files[0]).unwrap().lines().count(), 4);
        let one = dir.join("chosen.waypoints");
        write_plans(&log, &[(PlanKind::Mission, 1)], &one, "f").unwrap();
        assert_eq!(std::fs::read_to_string(&one).unwrap().lines().count(), 3);
        std::fs::remove_dir_all(&dir).unwrap();

        // An ROI target is a placemark but not part of the path.
        let mut m = log.plans.get(PlanKind::Mission)[1].clone();
        m.items.push(MissionItem { lat: -36.0, ..item(2, 201, 0.0) });
        log.plans.set(PlanKind::Mission, vec![log.plans.get(PlanKind::Mission)[0].clone(), m]);
        let k = kml(&log, &Track::default(), "f", &crate::discrete::LogEnums::bundled());
        let last = k.split("Mission 2 of 2").nth(1).unwrap();
        let path = last.split("Mission path").nth(1).unwrap().split("</LineString>").next().unwrap();
        assert!(last.contains("DO_SET_ROI") || last.contains("201"), "ROI placemark");
        assert!(!path.contains("-36.0000000"), "ROI not on the path");
        assert!(k.contains("Mission 1 of 2") && k.contains("Mission 2 of 2") && k.contains("Inclusion polygon"));
        // The ring closes back on its first vertex.
        let ring = k.split("Inclusion polygon").nth(1).unwrap();
        let coords: Vec<&str> = ring
            .split("<coordinates>")
            .nth(1)
            .unwrap()
            .split("</coordinates>")
            .next()
            .unwrap()
            .split_whitespace()
            .collect();
        assert_eq!((coords.len(), coords.first()), (4, coords.last()));
    }

    #[test]
    fn condition_span_finds_first_and_last_match() {
        let mut log = Log::new(logcore::LogFormat::DataFlashBin);
        log.messages.insert(
            "GPS".into(),
            logcore::MsgTable {
                name: "GPS".into(),
                base: "GPS".into(),
                instance: None,
                fields: vec![logcore::FieldMeta { name: "Status".into(), ..Default::default() }],
                columns: vec![logcore::Column::Num(vec![1.0, 3.0, 2.0, 3.0, 0.0])],
                time: vec![1.0, 2.0, 3.0, 5.5, 8.0],
            },
        );
        assert_eq!(condition_span(&log, "GPS.Status >= 3").unwrap(), (2.0, 5.5));
        assert!(condition_span(&log, "GPS.Status > 9").is_err());
    }
}
