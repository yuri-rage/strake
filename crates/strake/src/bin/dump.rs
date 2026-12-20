//! Command-line dump of a log, used for verification and benchmarking.
//!
//! strake-dump [--dialect DIR] LOG                 summary
//! strake-dump [--dialect DIR] LOG MSG [FIELD...]  CSV of one message type

use std::io::Write;
use std::time::Instant;

const USAGE: &str = "usage: strake-dump [--dialect DIR] LOG [MSG [FIELD...]]

  LOG                 summary: vehicle, time range, counts, warnings, modes and events
  LOG MSG [FIELD...]  CSV of one message type (all fields, or the ones named)

  --dialect DIR       MAVLink definitions for .tlog files (default: as the app uses)";

/// Write a CSV cell: quoted when it holds a comma, quote or line break (strings, arrays).
fn csv_cell(out: &mut impl Write, s: &str) -> std::io::Result<()> {
    if s.contains([',', '"', '\n', '\r']) {
        write!(out, "\"{}\"", s.replace('"', "\"\""))
    } else {
        out.write_all(s.as_bytes())
    }
}

/// One message type's columns `idx` as CSV on stdout, header first.
fn write_csv(t: &logcore::MsgTable, idx: &[usize]) -> std::io::Result<()> {
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    let mut row = |cells: &mut dyn Iterator<Item = String>| -> std::io::Result<()> {
        for (k, c) in cells.enumerate() {
            if k > 0 {
                out.write_all(b",")?;
            }
            csv_cell(&mut out, &c)?;
        }
        out.write_all(b"\n")
    };
    row(&mut idx.iter().map(|&i| t.fields[i].name.clone()))?;
    for r in 0..t.len() {
        row(&mut idx.iter().map(|&i| t.columns[i].display(r)))?;
    }
    drop(row);
    out.flush()
}

fn main() {
    let args = match strake::cli::parse() {
        Ok(strake::cli::Parsed::Run(a)) => a,
        Ok(strake::cli::Parsed::Help) => {
            println!("{USAGE}");
            return;
        }
        Ok(strake::cli::Parsed::Version) => {
            println!("strake-dump {}", strake::cli::VERSION);
            return;
        }
        Err(e) => {
            eprintln!("error: {e}\n\n{USAGE}");
            std::process::exit(2);
        }
    };
    let Some(path) = args.positional.first().map(std::path::PathBuf::from) else {
        eprintln!("{USAGE}");
        std::process::exit(2);
    };
    // Message and field names are ASCII in every log format.
    let names: Vec<String> = args.positional[1..].iter().map(|s| s.to_string_lossy().into_owned()).collect();
    let t0 = Instant::now();
    let log = match strake::load::load(&path, &args.load_dialect()) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    };
    let dt = t0.elapsed();
    if let Some(msg) = names.first() {
        let Some(t) = log.table(msg) else {
            eprintln!("no message {msg}");
            std::process::exit(1);
        };
        let idx: Vec<usize> = if names.len() > 1 {
            let (found, missing): (Vec<_>, Vec<_>) =
                names[1..].iter().map(|f| (f, t.field_index(f))).partition(|x| x.1.is_some());
            if !missing.is_empty() {
                let missing: Vec<&str> = missing.iter().map(|x| x.0.as_str()).collect();
                let have: Vec<&str> = t.fields.iter().map(|f| f.name.as_str()).collect();
                eprintln!("{msg} has no field {}; its fields: {}", missing.join(", "), have.join(", "));
                std::process::exit(1);
            }
            found.into_iter().filter_map(|x| x.1).collect()
        } else {
            (0..t.fields.len().min(t.columns.len())).collect()
        };
        if let Err(e) = write_csv(t, &idx) {
            // A reader that stopped early (`| head`) is not an error.
            if e.kind() != std::io::ErrorKind::BrokenPipe {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    // A reader that stopped early (`| head`) is not an error.
    if let Err(e) = summary(&log, &path, dt, &mut std::io::stdout().lock()) {
        if e.kind() != std::io::ErrorKind::BrokenPipe {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    }
}

fn summary(
    log: &logcore::Log,
    path: &std::path::Path,
    dt: std::time::Duration,
    out: &mut impl std::io::Write,
) -> std::io::Result<()> {
    let rows: usize = log.messages.values().map(|t| t.len()).sum();
    writeln!(out, "parsed {} ({:.1} MB) in {:.3}s", path.display(), log.file_size as f64 / 1e6, dt.as_secs_f64())?;
    writeln!(out, "vehicle: {}  firmware: {:?}  board: {:?}", log.vehicle.label(), log.firmware, log.board)?;
    writeln!(out, "time: {:.1}s .. {:.1}s ({:.1}s)", log.t_min, log.t_max, log.duration())?;
    writeln!(
        out,
        "{} message types, {} rows, {} params, {} text, {} events, {} modes, plans (items per version) {}",
        log.messages.len(),
        rows,
        log.params.len(),
        log.text.len(),
        log.events.len(),
        log.modes.len(),
        logcore::PlanKind::ALL
            .iter()
            .map(|&k| format!(
                "{}: {}",
                k.slug(),
                log.plans.get(k).iter().map(|m| m.items.len().to_string()).collect::<Vec<_>>().join("+")
            ))
            .collect::<Vec<_>>()
            .join(", ")
    )?;
    for w in &log.warnings {
        writeln!(out, "warning: {w}")?;
    }
    for m in &log.modes {
        writeln!(out, "  {:>8.2}  MODE {}", m.time, m.name)?;
    }
    for e in &log.events {
        writeln!(out, "  {:>8.2}  {:?} {}", e.time, e.kind, e.desc)?;
    }
    Ok(())
}
