//! Command-line conversions.
//!
//! strake-convert to-text   IN.bin  OUT.log
//! strake-convert to-bin    IN.log  OUT.bin
//! strake-convert anonymize IN.bin  OUT.bin   (--dry-run IN.bin: list what would change)
//! strake-convert slice     IN.bin  OUT.bin T0 T1   (log time in seconds; --anonymize too)
//! strake-convert slice     IN.tlog OUT.tlog T0 T1  (or --where EXPR instead of T0 T1)
//!   (slice, anonymize: --notes writes the log's notes into the output)
//! strake-convert notes     IN.bin  OUT.bin   (a copy with the log's notes written into it)
//! strake-convert mat       IN      OUT.mat   (.bin or .tlog, in Mission Planner's layout)
//! strake-convert kml       IN      OUT.kml|OUT.kmz
//! strake-convert plans     IN      OUTDIR   (every mission, fence and rally version as .waypoints)
//! strake-convert replay    IN.tlog udp:HOST:PORT   (send it again, as recorded; --speed X)

use std::path::Path;
use strake::{export, load, util::Track};

const USAGE: &str = "usage: strake-convert [--dialect DIR] COMMAND INPUT OUTPUT

  to-text   IN.bin  OUT.log   DataFlash binary to text
  to-bin    IN.log  OUT.bin   DataFlash text to binary
  anonymize IN.bin  OUT.bin   move positions to a random place (limits: docs/exports.md);
                              with --dry-run and no OUT, list what would change
  slice     IN      OUT T0 T1 the records/frames from T0 to T1 seconds (log time, as
                              strake-dump shows it), with formats, parameters, plans and
                              the state at T0; works on .bin and .tlog
  slice     IN      OUT --where EXPR
                              slice to the first..last time where EXPR is true
  notes     IN.bin  OUT.bin   a copy of the whole log with its notes (yours from the
                              app, and any it carries) written into it
  mat       IN      OUT.mat   every message as a MATLAB matrix, in Mission Planner's
                              layout; works on .bin and .tlog
  kml       IN      OUT.kml   flight path, missions, fences and rally points (.kmz: zipped)
  plans     IN      OUTDIR    every mission, fence and rally version as .waypoints
  replay    IN.tlog udp:HOST:PORT
                              send a .tlog's messages over UDP at their recorded
                              pace, to try File → Connect… without a vehicle

  --dialect DIR       MAVLink definitions for .tlog files (default: as the app uses)
  --dry-run           anonymize: write nothing, list the fields it would change
  --anonymize         slice (.bin): anonymize the slice too
  --where EXPR        slice: use the time span where EXPR is true instead of T0 T1
  --notes             slice, anonymize: write the log's notes (yours from the app,
                      and any the input carries) into the output (.tlog: a
                      .notes.json file beside it); without it, the output holds none
  --speed X           replay: X times as fast as recorded (default 1)";

/// The notes to write into an output of `input` (in `range`), if `--notes` asks.
fn notes(args: &strake::cli::Args, input: &Path, range: Option<(f64, f64)>) -> anyhow::Result<export::ExportNotes> {
    if !args.notes {
        return Ok(Default::default());
    }
    let (key, notes) = strake::notes::for_file(input, range)?;
    Ok(export::ExportNotes { key, notes })
}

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
    if args.notes && !matches!(command.as_ref(), "slice" | "anonymize") || args.notes && dry {
        eprintln!("error: --notes is for slice and anonymize only\n\n{USAGE}");
        std::process::exit(2);
    }
    if args.speed.is_some() && command != "replay" {
        eprintln!("error: --speed is for replay only\n\n{USAGE}");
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
        "anonymize" if dry => export::anonymize_file(input, None, &Default::default()).map(|(r, _)| {
            format!("dry run, nothing written: {}\n{}", export::describe_report(&r), export::list_report_fields(&r))
        }),
        "anonymize" => notes(&args, input, None).and_then(|n| {
            export::anonymize_file(input, Some(out), &n).map(|(r, s)| format!("{}{s}", export::describe_report(&r)))
        }),
        "notes" => strake::notes::for_file(input, None).and_then(|(key, notes)| {
            anyhow::ensure!(!notes.is_empty(), "{} has no notes", input.display());
            export::notes_copy_file(input, out, &export::ExportNotes { key, notes })
        }),
        "slice" if input.extension().is_some_and(|e| ["csv", "tsv"].iter().any(|x| e.eq_ignore_ascii_case(x))) => {
            Err(anyhow::anyhow!("slice takes a .bin or .tlog log, not a CSV file"))
        }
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
                let n = notes(&args, input, Some((t0, t1)))?;
                if is_tlog {
                    anyhow::ensure!(!args.anonymize, "--anonymize is not supported for .tlog files");
                    export::slice_tlog_file(input, out, &args.load_dialect(), t0, t1, &n)
                } else {
                    export::slice_file(input, out, t0, t1, args.anonymize, &n)
                }
            })
        }
        "mat" => export::mat_file(input, out, &args.load_dialect()).map(|s| format!("ok ({s})")),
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
        "replay" => replay(input, &a[2].to_string_lossy(), &args.load_dialect(), args.speed.unwrap_or(1.0)),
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

/// Send a .tlog's frames to `udp:HOST:PORT` at their recorded spacing (divided by `speed`).
fn replay(input: &Path, to: &str, dialect: &tlog::Dialect, speed: f64) -> anyhow::Result<String> {
    let addr = to
        .strip_prefix("udp:")
        .ok_or_else(|| anyhow::anyhow!("replay sends over UDP: give udp:HOST:PORT or udp:PORT"))?;
    let addr = if addr.contains(':') { addr.to_string() } else { format!("127.0.0.1:{addr}") };
    let data = std::fs::read(input)?;
    let frames = tlog::frames(&data, dialect);
    anyhow::ensure!(!frames.is_empty(), "no MAVLink frames in {}", input.display());
    let sock = std::net::UdpSocket::bind("0.0.0.0:0")?;
    sock.connect(&addr)?;
    let start = std::time::Instant::now();
    let at = recorded_pace(&frames);
    eprintln!(
        "sending {} messages ({:.0} s recorded) to {addr}; Ctrl+C stops",
        frames.len(),
        at.last().unwrap_or(&0.0)
    );
    for ((_, frame), at) in frames.iter().zip(&at) {
        let due = std::time::Duration::from_secs_f64(at / speed);
        if let Some(wait) = due.checked_sub(start.elapsed()) {
            std::thread::sleep(wait);
        }
        // Nobody listening yet is fine (a refused send on some systems): go on.
        let _ = sock.send(frame);
    }
    Ok(format!("ok ({} messages in {:.1} s)", frames.len(), start.elapsed().as_secs_f64()))
}

/// When to send each frame, in seconds from the first, as recorded. A step out of reason
/// (backwards, from a corrupt stamp, or a gap of minutes) counts as no wait, so it can
/// neither dump the rest at once nor stall the replay for hours.
fn recorded_pace(frames: &[(i64, &[u8])]) -> Vec<f64> {
    const LONGEST_WAIT: f64 = 10.0;
    let mut at = 0.0;
    let mut prev: Option<i64> = None;
    frames
        .iter()
        .map(|&(ts, _)| {
            if let Some(p) = prev {
                let step = (ts - p) as f64 / 1e6;
                if (0.0..=LONGEST_WAIT).contains(&step) {
                    at += step;
                }
            }
            prev = Some(ts);
            at
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn replay_paces_frames_and_skips_bad_stamps() {
        let f: &[u8] = &[];
        let s = 1_700_000_000_000_000i64;
        // A corrupt stamp (1970) first, then 0.5 s steps, a 2-hour gap, and on.
        let frames = [(5, f), (s, f), (s + 500_000, f), (s + 7_200_000_000, f), (s + 7_200_500_000, f)];
        assert_eq!(super::recorded_pace(&frames), [0.0, 0.0, 0.5, 0.5, 1.0]);
    }
}
