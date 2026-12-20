#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "usage: strake [LOG...]

Opens the ArduPilot logs given (DataFlash .bin / .log, MAVLink .tlog) in the log viewer.

  -h, --help     show this help
  -V, --version  show the version
  --             treat everything after as a file, even if it starts with -";

fn main() -> ExitCode {
    let mut files: Vec<PathBuf> = Vec::new();
    let mut options_done = false;
    for arg in std::env::args_os().skip(1) {
        match arg.to_str() {
            Some("--") if !options_done => options_done = true,
            Some("-h" | "--help") if !options_done => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            Some("-V" | "--version") if !options_done => {
                println!("strake {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            Some(s) if !options_done && s.starts_with('-') && s.len() > 1 => {
                eprintln!("strake: unknown option {s}\n\n{USAGE}");
                return ExitCode::from(2);
            }
            _ => files.push(arg.into()),
        }
    }

    install_crash_log();

    // wgpu first (Vulkan, Metal, DX12); OpenGL for machines where it can't start, such as
    // virtual machines and older laptops without a usable GPU driver.
    let mut errors = Vec::new();
    for renderer in [eframe::Renderer::Wgpu, eframe::Renderer::Glow] {
        match run(renderer, files.clone()) {
            Ok(()) => return ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("strake: the {renderer:?} renderer could not start: {e}");
                errors.push(format!("{renderer:?}: {e}"));
            }
        }
    }
    let text = format!("Strake could not open its window.\n\n{}", errors.join("\n"));
    let log = append_crash_log(&text);
    eprintln!("{text}");
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title("Strake")
        .set_description(match log {
            Some(p) => format!("{text}\n\nThis was saved to {}", p.display()),
            None => text,
        })
        .show();
    ExitCode::FAILURE
}

fn run(renderer: eframe::Renderer, files: Vec<PathBuf>) -> eframe::Result {
    let options = eframe::NativeOptions {
        renderer,
        viewport: egui::ViewportBuilder::default()
            .with_title("Strake — ArduPilot log viewer")
            .with_inner_size([1500.0, 950.0])
            .with_drag_and_drop(true)
            .with_app_id("strake")
            .with_icon(strake::icon::app_icon()),
        // Scripted screenshot runs leave the user's saved window size alone.
        persist_window: std::env::var_os("STRAKE_SCREENSHOT").is_none_or(|s| s.is_empty()),
        ..Default::default()
    };
    eframe::run_native("strake", options, Box::new(|cc| Ok(Box::new(strake::app::App::new(cc, files)))))
}

/// Where crashes are written: release builds on Windows have no console to print them to.
fn crash_log_path() -> Option<PathBuf> {
    directories::ProjectDirs::from("org", "ardupilot-tools", "strake").map(|d| d.data_dir().join("crash.log"))
}

/// Append `text` to the crash log, with the time and version; the log's path if written.
fn append_crash_log(text: &str) -> Option<PathBuf> {
    use std::io::Write;
    let path = crash_log_path()?;
    std::fs::create_dir_all(path.parent()?).ok()?;
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&path).ok()?;
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    writeln!(f, "---- strake {} at {secs} (Unix time)\n{text}\n", env!("CARGO_PKG_VERSION")).ok()?;
    Some(path)
}

/// Panics go to the crash log as well as stderr. One on the UI thread ends the program, so
/// it is also shown in a dialog; worker threads' panics are caught and shown in the app.
fn install_crash_log() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        default(info);
        let thread = std::thread::current();
        let name = thread.name().unwrap_or("unnamed");
        let backtrace = std::backtrace::Backtrace::force_capture();
        let text = format!("panic on thread {name}: {info}\n{backtrace}");
        let log = append_crash_log(&text);
        if name == "main" {
            let saved = log.map(|p| format!("\n\nDetails were saved to {}", p.display())).unwrap_or_default();
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Error)
                .set_title("Strake crashed")
                .set_description(format!("Strake stopped because of an error: {info}{saved}"))
                .show();
        }
    }));
}
