//! Argument handling shared by the command-line tools.

use std::ffi::OsString;
use std::path::PathBuf;

/// A tool's arguments: positional ones (as given, so non-UTF-8 paths survive) and the
/// options every tool takes.
pub struct Args {
    pub positional: Vec<OsString>,
    /// `--dialect DIR`: MAVLink definitions for `.tlog` files.
    pub dialect: Option<PathBuf>,
    /// `--dry-run`: report what a command would change, and write nothing.
    pub dry_run: bool,
    /// `--anonymize`: anonymize what a command writes.
    pub anonymize: bool,
    /// `--notes`: write the log's notes into a slice or anonymized copy.
    pub notes: bool,
    /// `--where EXPR`: slice to the time span where `EXPR` is true.
    pub where_cond: Option<String>,
    /// `--speed X`: replay this many times as fast as recorded.
    pub speed: Option<f64>,
}

/// What the command line asks for.
pub enum Parsed {
    Run(Args),
    Help,
    Version,
}

/// Parse `std::env::args_os()`. `-h`/`--help` and `-V`/`--version` stand alone; `--dialect
/// DIR` may come anywhere; `--` ends the options (for a file named like one).
pub fn parse() -> Result<Parsed, String> {
    parse_from(std::env::args_os().skip(1))
}

fn speed(s: &str) -> Result<f64, String> {
    s.trim()
        .parse::<f64>()
        .ok()
        .filter(|v| *v > 0.0 && v.is_finite())
        .ok_or_else(|| format!("--speed: \"{s}\" is not a positive number"))
}

fn parse_from(args: impl IntoIterator<Item = OsString>) -> Result<Parsed, String> {
    let mut it = args.into_iter();
    let mut out = Args {
        positional: Vec::new(),
        dialect: None,
        dry_run: false,
        anonymize: false,
        notes: false,
        where_cond: None,
        speed: None,
    };
    while let Some(a) = it.next() {
        match a.to_str() {
            Some("--") => {
                out.positional.extend(it);
                break;
            }
            Some("-h" | "--help") => return Ok(Parsed::Help),
            Some("-V" | "--version") => return Ok(Parsed::Version),
            Some("--dry-run") => out.dry_run = true,
            Some("--anonymize") => out.anonymize = true,
            Some("--notes") => out.notes = true,
            Some("--dialect") => {
                out.dialect = Some(it.next().ok_or("--dialect needs a folder")?.into());
            }
            Some(s) if s.starts_with("--dialect=") => out.dialect = Some(s["--dialect=".len()..].into()),
            Some("--where") => {
                out.where_cond = Some(it.next().ok_or("--where needs an expression")?.to_string_lossy().into_owned());
            }
            Some(s) if s.starts_with("--where=") => out.where_cond = Some(s["--where=".len()..].into()),
            Some("--speed") => {
                let v = it.next().ok_or("--speed needs a number")?;
                out.speed = Some(speed(&v.to_string_lossy())?);
            }
            Some(s) if s.starts_with("--speed=") => out.speed = Some(speed(&s["--speed=".len()..])?),
            Some(s) if s.starts_with('-') && s.len() > 1 => return Err(format!("unknown option {s}")),
            _ => out.positional.push(a),
        }
    }
    Ok(Parsed::Run(out))
}

impl Args {
    /// The MAVLink dialect to read `.tlog` files with, reporting a fallback on stderr.
    pub fn load_dialect(&self) -> tlog::Dialect {
        let (d, _, note) = crate::dialects::load_active(self.dialect.as_deref());
        if let Some(n) = note {
            eprintln!("warning: {n}");
        }
        d
    }
}

/// The build's version, as the app reports it.
pub const VERSION: &str = env!("STRAKE_BUILD_VERSION");

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Args, String> {
        match parse_from(args.iter().map(OsString::from))? {
            Parsed::Run(a) => Ok(a),
            _ => Err("not a run".into()),
        }
    }

    #[test]
    fn parses_options_and_positionals() {
        let a = run(&["log.bin", "--dialect", "/d", "ATT", "Roll"]).unwrap();
        assert_eq!(a.positional, ["log.bin", "ATT", "Roll"].map(OsString::from));
        assert_eq!(a.dialect.as_deref(), Some(std::path::Path::new("/d")));
        let a = run(&["--dialect=/d", "--", "-odd name.bin"]).unwrap();
        assert_eq!(a.positional, [OsString::from("-odd name.bin")]);
        assert!(run(&["--bogus"]).is_err());
        assert!(run(&["anonymize", "--dry-run", "x.bin"]).unwrap().dry_run);
        assert_eq!(
            run(&["slice", "--where", "GPS.Status < 3", "a.bin", "b.bin"]).unwrap().where_cond.as_deref(),
            Some("GPS.Status < 3")
        );
        assert_eq!(
            run(&["slice", "--where=BAT.Volt<11", "a.bin", "b.bin"]).unwrap().where_cond.as_deref(),
            Some("BAT.Volt<11")
        );
        assert!(run(&["--where"]).is_err());
        assert_eq!(run(&["replay", "a.tlog", "udp:14550", "--speed", "4"]).unwrap().speed, Some(4.0));
        assert!(run(&["--speed", "0"]).is_err());
        assert!(run(&["--dialect"]).is_err());
        assert!(matches!(parse_from(["x", "-V"].map(OsString::from)), Ok(Parsed::Version)));
    }
}
