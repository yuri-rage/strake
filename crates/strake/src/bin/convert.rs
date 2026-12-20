//! Command-line conversions.
//!
//! strake-convert to-text   IN.bin  OUT.log
//! strake-convert to-bin    IN.log  OUT.bin
//! strake-convert anonymize IN.bin  OUT.bin
//! strake-convert kml       IN      OUT.kml|OUT.kmz
//! strake-convert plans     IN      OUTDIR   (every mission, fence and rally version as .waypoints)

use std::path::Path;
use strake::{dialects, export, load, util::Track};

const USAGE: &str = "usage: strake-convert COMMAND INPUT OUTPUT

  to-text   IN.bin  OUT.log   DataFlash binary to text
  to-bin    IN.log  OUT.bin   DataFlash text to binary
  anonymize IN.bin  OUT.bin   move positions to a random place (see the README for limits)
  kml       IN      OUT.kml   flight path, missions, fences and rally points (.kmz: zipped)
  plans     IN      OUTDIR    every mission, fence and rally version as .waypoints";

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    match a.first().map(String::as_str) {
        Some("-h" | "--help") => {
            println!("{USAGE}");
            return;
        }
        Some("-V" | "--version") => {
            println!("strake-convert {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        _ => {}
    }
    if a.len() != 3 {
        eprintln!("{USAGE}");
        std::process::exit(2);
    }
    let (input, out) = (Path::new(&a[1]), Path::new(&a[2]));
    let r: anyhow::Result<String> = match a[0].as_str() {
        "to-text" => export::bin_to_text_file(input, out).map(|_| "ok".into()),
        "to-bin" => export::text_to_bin_file(input, out).map(|bad| format!("ok ({bad} lines skipped)")),
        "anonymize" => export::anonymize_file(input, out).map(|r| export::describe_report(&r)),
        "kml" => load::load(input, &dialects::load_active(None).0).and_then(|log| {
            let t = Track::from_log(&log);
            export::write_kml(&log, &t, out).map(|_| format!("ok ({} track points)", t.t.len()))
        }),
        "plans" => load::load(input, &dialects::load_active(None).0).and_then(|log| {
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
