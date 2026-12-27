//! The panes' options kept between sessions: how each pane shows things, never what
//! belongs to a log (a compass, an expression, a held time range, the camera on a track).
//! Each pane's module says which of its options these are. Filters that hide most of a
//! pane (Parameters' Changed in log, the Log finder's Armed only) and playback speed start
//! afresh each session.

use crate::state::AppState;

#[derive(Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PanePrefs {
    pub map: crate::map::Prefs,
    pub view3d: crate::view3d::Prefs,
    pub messages: crate::messages::Prefs,
    pub rows: crate::rows::Prefs,
    pub xy: crate::xy::Prefs,
    pub spectrum: crate::spectrum::Prefs,
    pub pid_review: crate::pid_review::Prefs,
    pub magfit: crate::magfit::Prefs,
    pub airspeed_fit: crate::airspeed_fit::Prefs,
    pub sysid: crate::sysid::Prefs,
    pub analytic_tune: crate::analytic_tune::Prefs,
    pub log_finder: crate::log_finder::Prefs,
    pub plot: crate::plot::Prefs,
}

impl PanePrefs {
    /// The panes' options as they are now.
    pub fn capture(st: &AppState) -> PanePrefs {
        PanePrefs {
            map: st.map.prefs(),
            view3d: st.view3d.prefs(),
            messages: st.messages.prefs(),
            rows: st.rows.prefs(),
            xy: st.xy.prefs(),
            spectrum: st.spectrum.prefs(),
            pid_review: st.pid_review.prefs(),
            magfit: st.magfit.prefs(),
            airspeed_fit: st.airspeed_fit.prefs(),
            sysid: st.sysid.prefs(),
            analytic_tune: st.analytic_tune.prefs(),
            log_finder: st.log_finder.prefs(),
            plot: crate::plot::prefs(),
        }
    }

    /// Set the panes' options to these.
    pub fn apply(&self, st: &mut AppState) {
        st.map.set_prefs(&self.map);
        st.view3d.set_prefs(&self.view3d);
        st.messages.set_prefs(&self.messages);
        st.rows.set_prefs(&self.rows);
        st.xy.set_prefs(&self.xy);
        st.spectrum.set_prefs(&self.spectrum);
        st.pid_review.set_prefs(&self.pid_review);
        st.magfit.set_prefs(&self.magfit);
        st.airspeed_fit.set_prefs(&self.airspeed_fit);
        st.sysid.set_prefs(&self.sysid);
        st.analytic_tune.set_prefs(&self.analytic_tune);
        st.log_finder.set_prefs(&self.log_finder);
        crate::plot::set_prefs(&self.plot);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Settings files from before these options were kept still load, with the panes' defaults.
    #[test]
    fn old_settings_files_load_with_defaults() {
        let s: crate::state::Settings = ron::from_str("(theme: Dark)").unwrap();
        assert!(s.panes == PanePrefs::default());
        let p: PanePrefs = ron::from_str("(messages: (text: false))").unwrap();
        assert!(!p.messages.text && p.messages.events, "a missing field takes its default");
        let text = ron::to_string(&p).unwrap();
        assert!(ron::from_str::<PanePrefs>(&text).unwrap() == p);
    }
}
