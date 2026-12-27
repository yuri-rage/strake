//! ArduPilot log review tool.
//!
//! Only what the binaries use is public, so the compiler reports unused code in the rest.

mod airspeed_fit;
pub mod app;
mod browser;
mod cache;
mod camera;
pub mod cli;
mod clock;
#[cfg(test)]
mod color_check;
mod custom;
mod diagnostics;
pub mod dialects;
mod dialog;
mod dialogs;
pub mod dirs;
pub mod discrete;
mod dronecan;
mod embedded_files;
pub mod export;
mod faults;
mod filter_sim;
mod help;
mod hud;
pub mod icon;
mod info;
mod layout;
mod live;
pub mod load;
mod log_finder;
mod magfit;
mod map;
mod messages;
mod minimal_params;
mod motor_diagram;
mod net;
pub mod notes;
mod notes_pane;
mod pane_prefs;
mod params;
mod pid_review;
mod playback;
mod plot;
mod plot_export;
mod plot_zoom;
mod preferences;
mod presets;
mod raster;
mod releases;
mod rows;
mod saved_workspaces;
mod screenshot;
mod series_editor;
mod spectrum;
mod state;
mod sticks;
mod system;
mod terrain;
#[cfg(test)]
mod test_logs;
mod theme;
mod time_filter;
mod timing;
mod toasts;
mod tool_hints;
#[cfg(test)]
mod ui_test;
mod units;
mod updates;
pub mod util;
mod vehicle_icon;
mod vehicle_model;
mod video;
mod view3d;
mod wmm;
mod xy;
