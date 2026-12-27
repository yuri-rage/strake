//! Plot sources: the log fields a tuning or analysis tool reads, plotted above it so a clean
//! stretch of flight (a chirp, a hover, a cruise leg) can be picked by zooming the plots.

use crate::state::AppState;
use logcore::Log;

/// The tools with sources to plot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Spectrum,
    PidReview,
    AnalyticTune,
    SysId,
    MagFit,
    AirspeedFit,
}

/// A plot's title and graph spec (`MSG.Field …`, `:2` on the right axis).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sources {
    pub title: String,
    pub spec: String,
}

impl Sources {
    /// `None` when no field was found.
    pub fn new(title: impl Into<String>, fields: Vec<String>) -> Option<Self> {
        (!fields.is_empty()).then(|| Sources { title: title.into(), spec: fields.join(" ") })
    }
}

impl Tool {
    pub const ALL: [Tool; 6] =
        [Tool::Spectrum, Tool::PidReview, Tool::AnalyticTune, Tool::SysId, Tool::MagFit, Tool::AirspeedFit];

    pub fn label(self) -> &'static str {
        match self {
            Tool::Spectrum => "Spectrum",
            Tool::PidReview => "PID review",
            Tool::AnalyticTune => "Analytic Tune",
            Tool::SysId => "SysID",
            Tool::MagFit => "MAGFit",
            Tool::AirspeedFit => "Airspeed Fit",
        }
    }

    /// The tool reads DataFlash logs only (as the panes grayed while live).
    pub fn dataflash_only(self) -> bool {
        self != Tool::Spectrum
    }

    /// The fields the tool reads from the current log, as its controls are set now.
    pub fn sources(self, st: &AppState) -> Option<Sources> {
        let log = &st.current_log()?.log;
        match self {
            Tool::Spectrum => st.spectrum.plot_sources(log),
            Tool::PidReview => st.pid_review.plot_sources(log),
            Tool::AnalyticTune => st.analytic_tune.plot_sources(log),
            Tool::SysId => st.sysid.plot_sources(log),
            Tool::MagFit => st.magfit.plot_sources(log),
            Tool::AirspeedFit => st.airspeed_fit.plot_sources(log),
        }
    }
}

/// `NAME.field` for the first instance of message `msg` that logs `field`, as the plots
/// name it (`IMU[0].GyrX`, `RATE.R`).
pub fn field(log: &Log, msg: &str, field: &str) -> Option<String> {
    log.messages
        .values()
        .filter(|t| (t.name == msg || t.base == msg) && t.has_num(field))
        .min_by_key(|t| t.instance.unwrap_or(-1))
        .map(|t| format!("{}.{field}", t.name))
}

/// The tool's Plot sources button: asks the app to plot them.
pub fn button(ui: &mut egui::Ui, request: &mut Option<Tool>, tool: Tool) {
    if ui
        .button("Plot sources")
        .on_hover_text("Plot the fields this tool reads: in the active plot if it is empty, else in a new plot")
        .clicked()
    {
        *request = Some(tool);
    }
}
