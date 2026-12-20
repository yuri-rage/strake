//! Command-line dump of a log, used for verification and benchmarking.
//!
//! strake-dump LOG                 summary
//! strake-dump LOG MSG [FIELD...]  CSV of one message type

use std::io::Write;
use std::time::Instant;

const USAGE: &str = "usage: strake-dump LOG [MSG [FIELD...]]

  LOG                 summary: vehicle, time range, counts, warnings, modes and events
  LOG MSG [FIELD...]  CSV of one message type (all fields, or the ones named)";

/// A CSV cell: quoted when it holds a comma, quote or line break (strings, arrays).
fn csv_cell(s: String) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("-h" | "--help") => {
            println!("{USAGE}");
            return;
        }
        Some("-V" | "--version") => {
            println!("strake-dump {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        _ => {}
    }
    let Some(path) = args.first() else {
        eprintln!("{USAGE}");
        std::process::exit(2);
    };
    let t0 = Instant::now();
    let log = match strake::load::load(path.as_ref(), &strake::dialects::load_active(None).0) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    };
    let dt = t0.elapsed();
    if let Some(msg) = args.get(1) {
        let Some(t) = log.table(msg) else {
            eprintln!("no message {msg}");
            std::process::exit(1);
        };
        let idx: Vec<usize> = if args.len() > 2 {
            let (found, missing): (Vec<_>, Vec<_>) =
                args[2..].iter().map(|f| (f, t.field_index(f))).partition(|x| x.1.is_some());
            if !missing.is_empty() {
                let names: Vec<&str> = missing.iter().map(|x| x.0.as_str()).collect();
                let have: Vec<&str> = t.fields.iter().map(|f| f.name.as_str()).collect();
                eprintln!("{msg} has no field {}; its fields: {}", names.join(", "), have.join(", "));
                std::process::exit(1);
            }
            found.into_iter().filter_map(|x| x.1).collect()
        } else {
            (0..t.fields.len().min(t.columns.len())).collect()
        };
        let mut out = std::io::BufWriter::new(std::io::stdout().lock());
        let header: Vec<String> = idx.iter().map(|&i| csv_cell(t.fields[i].name.clone())).collect();
        let _ = writeln!(out, "{}", header.join(","));
        for r in 0..t.len() {
            let row: Vec<String> = idx.iter().map(|&i| csv_cell(t.columns[i].display(r))).collect();
            if writeln!(out, "{}", row.join(",")).is_err() {
                return;
            }
        }
        return;
    }
    let rows: usize = log.messages.values().map(|t| t.len()).sum();
    println!("parsed {} ({:.1} MB) in {:.3}s", path, log.file_size as f64 / 1e6, dt.as_secs_f64());
    println!("vehicle: {}  firmware: {:?}  board: {:?}", log.vehicle.label(), log.firmware, log.board);
    println!("time: {:.1}s .. {:.1}s ({:.1}s)", log.t_min, log.t_max, log.duration());
    println!(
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
    );
    for w in &log.warnings {
        println!("warning: {w}");
    }
    for m in &log.modes {
        println!("  {:>8.2}  MODE {}", m.time, m.name);
    }
    for e in &log.events {
        println!("  {:>8.2}  {:?} {}", e.time, e.kind, e.desc);
    }
}
