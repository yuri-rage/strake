#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "usage: strake [LOG...]

Opens the logs given (DataFlash .bin / .log, MAVLink .tlog, CSV / TSV) in the log viewer.

  -h, --help         show this help
  -V, --version      show the version
  --install-desktop  (Linux) install launcher entry and icon into ~/.local/share
  --                 treat everything after as a file, even if it starts with -";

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
                println!("strake {}", env!("STRAKE_BUILD_VERSION"));
                return ExitCode::SUCCESS;
            }
            Some("--install-desktop") if !options_done => {
                return install_desktop();
            }
            Some(s) if !options_done && s.starts_with('-') && s.len() > 1 => {
                eprintln!("strake: unknown option {s}\n\n{USAGE}");
                return ExitCode::from(2);
            }
            _ => files.push(arg.into()),
        }
    }

    install_crash_log();

    // wgpu first (Vulkan, Metal, DirectX 12 on Windows); OpenGL for machines where it can't
    // start, such as virtual machines and older laptops without a usable GPU driver.
    let mut errors = Vec::new();
    // STRAKE_RENDERER=glow starts on OpenGL (to check the fallback).
    let glow_only = std::env::var("STRAKE_RENDERER").is_ok_and(|v| v.eq_ignore_ascii_case("glow"));
    let renderers: &[eframe::Renderer] =
        if glow_only { &[eframe::Renderer::Glow] } else { &[eframe::Renderer::Wgpu, eframe::Renderer::Glow] };
    for &renderer in renderers {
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
        wgpu_options: wgpu_options(),
        ..Default::default()
    };
    eframe::run_native("strake", options, Box::new(|cc| Ok(Box::new(strake::app::App::new(cc, files)))))
}

/// The GPU setup. On Windows only DirectX 12 is tried: with every backend allowed, wgpu
/// also starts Vulkan, and some Vulkan drivers (Intel's igvk64.dll, for one) crash the
/// program while it starts, past any fallback. WGPU_BACKEND (vulkan, dx12, gl) still
/// chooses.
fn wgpu_options() -> eframe::egui_wgpu::WgpuConfiguration {
    #[allow(unused_mut)]
    let mut c = eframe::egui_wgpu::WgpuConfiguration::default();
    #[cfg(windows)]
    if std::env::var_os("WGPU_BACKEND").is_none() {
        if let eframe::egui_wgpu::WgpuSetup::CreateNew(n) = &mut c.wgpu_setup {
            n.instance_descriptor.backends = eframe::wgpu::Backends::DX12;
        }
    }
    c
}

/// Where crashes are written: release builds on Windows have no console to print them to.
fn crash_log_path() -> Option<PathBuf> {
    strake::dirs::data_dir().map(|d| d.join("crash.log"))
}

/// Append `text` to the crash log, with the time and version; the log's path if written.
fn append_crash_log(text: &str) -> Option<PathBuf> {
    use std::io::Write;
    let path = crash_log_path()?;
    std::fs::create_dir_all(path.parent()?).ok()?;
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&path).ok()?;
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    writeln!(f, "---- strake {} at {secs} (Unix time)\n{text}\n", env!("STRAKE_BUILD_VERSION")).ok()?;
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

#[cfg(target_os = "linux")]
fn install_desktop() -> ExitCode {
    let result = (|| -> anyhow::Result<(PathBuf, PathBuf)> {
        let base = directories::BaseDirs::new().ok_or_else(|| anyhow::anyhow!("could not determine home directory"))?;
        let data = base.data_local_dir();
        let apps_dir = data.join("applications");
        let icon_dir = data.join("icons/hicolor/256x256/apps");
        std::fs::create_dir_all(&apps_dir)?;
        std::fs::create_dir_all(&icon_dir)?;

        let icon_path = icon_dir.join("strake.png");
        std::fs::write(&icon_path, include_bytes!("../assets/strake-icon-256.png"))?;

        let exe = std::env::var_os("APPIMAGE").map(PathBuf::from).map(Ok).unwrap_or_else(std::env::current_exe)?;
        let exec = desktop_exec_arg(&exe.to_string_lossy());
        let desktop = format!(
            "[Desktop Entry]\n\
             Name=Strake\n\
             Comment=ArduPilot log viewer\n\
             Exec={exec} %F\n\
             Icon=strake\n\
             Type=Application\n\
             Categories=Utility;Science;\n\
             Terminal=false\n\
             StartupWMClass=strake\n\
             MimeType=text/csv;text/tab-separated-values;\n"
        );
        let desktop_path = apps_dir.join("strake.desktop");
        std::fs::write(&desktop_path, desktop)?;
        Ok((desktop_path, icon_path))
    })();
    match result {
        Ok((desktop, icon)) => {
            println!("Installed desktop entry: {}", desktop.display());
            println!("Installed icon: {}", icon.display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("strake: failed to install desktop entry: {e:#}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn install_desktop() -> ExitCode {
    eprintln!("strake: --install-desktop is only supported on Linux");
    ExitCode::FAILURE
}

// For --install-desktop, which only Linux has.
#[cfg(any(target_os = "linux", test))]
/// A path as one quoted argument of a `.desktop` file's `Exec=` key (Desktop Entry spec,
/// "The Exec key"): `"`, `` ` ``, `$` and `\` escaped inside the quotes, then backslashes
/// doubled by the string escaping applied before quoting, and `%` (a field code) as `%%`.
fn desktop_exec_arg(path: &str) -> String {
    let mut quoted = String::from("\"");
    for c in path.chars() {
        if matches!(c, '"' | '`' | '$' | '\\') {
            quoted.push('\\');
        }
        quoted.push(c);
    }
    quoted.push('"');
    quoted.replace('\\', "\\\\").replace('%', "%%")
}

#[cfg(test)]
mod tests {
    #[test]
    fn quotes_desktop_exec_paths() {
        assert_eq!(super::desktop_exec_arg("/opt/Strake.AppImage"), "\"/opt/Strake.AppImage\"");
        assert_eq!(super::desktop_exec_arg("/a b/$x\"%"), r#""/a b/\\$x\\"%%""#);
        assert_eq!(super::desktop_exec_arg(r"/a\b"), r#""/a\\\\b""#);
    }
}
