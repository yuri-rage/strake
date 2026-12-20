//! ArduPilot log review tool.
//!
//! Only what the binaries use is public, so the compiler reports unused code in the rest.

pub mod app;
mod browser;
mod camera;
pub mod cli;
mod clock;
mod diagnostics;
pub mod dialects;
mod dialog;
mod discrete;
pub mod export;
mod filter_sim;
mod help;
mod hud;
pub mod icon;
mod info;
mod layout;
pub mod load;
mod log_finder;
mod magfit;
mod map;
mod messages;
mod motor_diagram;
mod net;
mod params;
mod pid_review;
mod playback;
mod plot;
mod plot_export;
mod preferences;
mod presets;
mod rows;
mod screenshot;
mod series_editor;
mod spectrum;
mod state;
mod terrain;
mod theme;
mod toasts;
mod tool_hints;
mod updates;
pub mod util;
mod vehicle_icon;
mod view3d;
mod wmm;
mod xy;
