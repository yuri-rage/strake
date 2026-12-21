//! Development aid: `STRAKE_SCREENSHOT=out.png` saves one screenshot of the window after a
//! delay (`STRAKE_SCREENSHOT_DELAY` seconds, default 4) and then closes the app. Used to check
//! layouts and themes from scripts without anyone at the screen. A screenshot run saves no
//! settings, window geometry or UI state, so it never changes the user's setup.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub struct Screenshot {
    path: PathBuf,
    /// `STRAKE_POINTER=x,y` (points from the window's top left): a pointer resting there, for
    /// pictures of what hovering shows. The real pointer is ignored either way.
    pub pointer: Option<egui::Pos2>,
    at: f64,
    requested: bool,
    done: Arc<AtomicBool>,
}

impl Screenshot {
    pub fn from_env() -> Option<Self> {
        let path = PathBuf::from(std::env::var_os("STRAKE_SCREENSHOT").filter(|s| !s.is_empty())?);
        let at = std::env::var("STRAKE_SCREENSHOT_DELAY")
            .ok()
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|d| d.is_finite() && *d >= 0.0)
            .unwrap_or(4.0);
        let pointer = std::env::var("STRAKE_POINTER").ok().and_then(|v| {
            let (x, y) = v.split_once(',')?;
            Some(egui::pos2(x.trim().parse().ok()?, y.trim().parse().ok()?))
        });
        Some(Screenshot { path, pointer, at, requested: false, done: Arc::new(AtomicBool::new(false)) })
    }

    /// Call once per frame.
    pub fn tick(&mut self, ctx: &egui::Context) {
        if self.done.load(Ordering::Acquire) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if !self.requested && ctx.input(|i| i.time) >= self.at {
            self.requested = true;
            let (path, done, c) = (self.path.clone(), self.done.clone(), ctx.clone());
            ctx.request_screenshot(move |img| {
                let [w, h] = img.resolution();
                let rgba: Vec<u8> = img.pixels().iter().flat_map(|p| p.to_srgba_unmultiplied()).collect();
                match image::RgbaImage::from_raw(w as u32, h as u32, rgba).map(|im| im.save(&path)) {
                    Some(Ok(())) => eprintln!("screenshot saved to {}", path.display()),
                    Some(Err(e)) => eprintln!("screenshot failed: {e}"),
                    None => eprintln!("screenshot failed: bad image size"),
                }
                done.store(true, Ordering::Release);
                c.request_repaint();
            });
        }
        // Keep frames coming until the shot (a pause between them, not a busy loop).
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
    }
}
