//! Command-line conversions.
//!
//! strake-convert to-text   IN.bin  OUT.log
//! strake-convert to-bin    IN.log  OUT.bin
//! strake-convert anonymize IN.bin  OUT.bin   (--dry-run IN.bin: list what would change)
//! strake-convert slice     IN.bin  OUT.bin T0 T1   (log time in seconds; --anonymize too)
//! strake-convert slice     IN.tlog OUT.tlog T0 T1  (or --where EXPR instead of T0 T1)
//! strake-convert kml       IN      OUT.kml|OUT.kmz
//! strake-convert plans     IN      OUTDIR   (every mission, fence and rally version as .waypoints)

use std::path::Path;
use strake::{export, load, util::Track};

const USAGE: &str = "usage: strake-convert [--dialect DIR] COMMAND INPUT OUTPUT

  to-text   IN.bin  OUT.log   DataFlash binary to text
  to-bin    IN.log  OUT.bin   DataFlash text to binary
  anonymize IN.bin  OUT.bin   move positions to a random place (see the README for limits);
                              with --dry-run and no OUT, list what would change
  slice     IN      OUT T0 T1 the records/frames from T0 to T1 seconds (log time, as
                              strake-dump shows it), with formats, parameters, plans and
                              the state at T0; works on .bin and .tlog
  slice     IN      OUT --where EXPR
                              slice to the first..last time where EXPR is true
  kml       IN      OUT.kml   flight path, missions, fences and rally points (.kmz: zipped)
  plans     IN      OUTDIR    every mission, fence and rally version as .waypoints

  --dialect DIR       MAVLink definitions for .tlog files (default: as the app uses)
  --dry-run           anonymize: write nothing, list the fields it would change
  --anonymize         slice (.bin): anonymize the slice too
  --where EXPR        slice: use the time span where EXPR is true instead of T0 T1";

fn main() {
    let args = match strake::cli::parse() {
        Ok(strake::cli::Parsed::Run(a)) => a,
        Ok(strake::cli::Parsed::Help) => {
            println!("{USAGE}");
            return;
        }
        Ok(strake::cli::Parsed::Version) => {
            println!("strake-convert {}", strake::cli::VERSION);
            return;
        }
        Err(e) => {
            eprintln!("error: {e}\n\n{USAGE}");
            std::process::exit(2);
        }
    };
    let a = &args.positional;
    let command = a.first().map(|c| c.to_string_lossy()).unwrap_or_default();
    let dry = args.dry_run && command == "anonymize";
    if args.dry_run && !dry {
        eprintln!("error: --dry-run is for anonymize only\n\n{USAGE}");
        std::process::exit(2);
    }
    if args.anonymize && command != "slice" {
        eprintln!("error: --anonymize is for slice only (use the anonymize command)\n\n{USAGE}");
        std::process::exit(2);
    }
    if args.where_cond.is_some() && command != "slice" {
        eprintln!("error: --where is for slice only\n\n{USAGE}");
        std::process::exit(2);
    }
    let want = if command == "slice" && args.where_cond.is_none() { 5 } else { 3 };
    if a.len() != want && !(dry && a.len() == 2) {
        eprintln!("{USAGE}");
        std::process::exit(2);
    }
    let input = Path::new(&a[1]);
    let out = Path::new(a.get(2).unwrap_or(&a[1]));
    let r: anyhow::Result<String> = match command.as_ref() {
        "to-text" => export::bin_to_text_file(input, out).map(|_| "ok".into()),
        "to-bin" => export::text_to_bin_file(input, out).map(|bad| format!("ok ({bad} lines skipped)")),
        "anonymize" if dry => export::anonymize_file(input, None).map(|r| {
            format!("dry run, nothing written: {}\n{}", export::describe_report(&r), export::list_report_fields(&r))
        }),
        "anonymize" => export::anonymize_file(input, Some(out)).map(|r| export::describe_report(&r)),
        "slice" => {
            let is_tlog = input.extension().is_some_and(|e| e.eq_ignore_ascii_case("tlog"));
            let span = match &args.where_cond {
                Some(cond) => {
                    load::load(input, &args.load_dialect()).and_then(|log| export::condition_span(&log, cond))
                }
                None => {
                    let num = |i: usize| a[i].to_string_lossy().trim().parse::<f64>();
                    match (num(3), num(4)) {
                        (Ok(t0), Ok(t1)) => Ok((t0, t1)),
                        _ => Err(anyhow::anyhow!("T0 and T1 must be numbers (seconds)")),
                    }
                }
            };
            span.and_then(|(t0, t1)| {
                if is_tlog {
                    anyhow::ensure!(!args.anonymize, "--anonymize is not supported for .tlog files");
                    export::slice_tlog_file(input, out, &args.load_dialect(), t0, t1)
                } else {
                    export::slice_file(input, out, t0, t1, args.anonymize)
                }
            })
        }
        "kml" => load::load(input, &args.load_dialect()).and_then(|log| {
            let t = Track::from_log(&log);
            export::write_kml(&log, &t, out, &strake::discrete::LogEnums::load())
                .map(|_| format!("ok ({} track points)", t.t.len()))
        }),
        "plans" => load::load(input, &args.load_dialect()).and_then(|log| {
            let which: Vec<_> = logcore::PlanKind::ALL
                .into_iter()
                .flat_map(|k| (0..log.plans.get(k).len()).map(move |v| (k, v)))
                .collect();
            anyhow::ensure!(!which.is_empty(), "no missions, fences or rally points in this log");
            std::fs::create_dir_all(out)?;
            let stem = input.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            export::write_plans(&log, &which, out, &stem).map(|f| format!("ok ({} files)", f.len()))
        }),
        other => Err(anyhow::anyhow!("unknown command {other}")),
    };
    match r {
        Ok(s) => println!("{s}"),
        Err(e) => {
            eprintln!("error: {e:#}");
            std::process::exit(1);
        }
    }
}
