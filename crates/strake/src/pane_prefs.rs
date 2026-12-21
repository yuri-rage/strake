//! The panes' options kept between sessions: how each pane shows things, never what
//! belongs to a log (a compass, an expression, a held time range, the camera on a track).
//! Each pane's module says which of its options these are.

use crate::state::AppState;

#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PanePrefs {
    pub map: crate::map::Prefs,
    pub view3d: crate::view3d::Prefs,
    pub messages: crate::messages::Prefs,
    pub params: crate::params::Prefs,
    pub rows: crate::rows::Prefs,
    pub xy: crate::xy::Prefs,
    pub spectrum: crate::spectrum::Prefs,
    pub pid_review: crate::pid_review::Prefs,
    pub magfit: crate::magfit::Prefs,
    pub log_finder: crate::log_finder::Prefs,
    /// Playback speed (×).
    pub playback_speed: f64,
}

impl Default for PanePrefs {
    fn default() -> Self {
        PanePrefs {
            map: Default::default(),
            view3d: Default::default(),
            messages: Default::default(),
            params: Default::default(),
            rows: Default::default(),
            xy: Default::default(),
            spectrum: Default::default(),
            pid_review: Default::default(),
            magfit: Default::default(),
            log_finder: Default::default(),
            playback_speed: crate::playback::Playback::default().speed,
        }
    }
}

impl PanePrefs {
    /// The panes' options as they are now.
    pub fn capture(st: &AppState) -> PanePrefs {
        PanePrefs {
            map: st.map.prefs(),
            view3d: st.view3d.prefs(),
            messages: st.messages.prefs(),
            params: st.params.prefs(),
            rows: st.rows.prefs(),
            xy: st.xy.prefs(),
            spectrum: st.spectrum.prefs(),
            pid_review: st.pid_review.prefs(),
            magfit: st.magfit.prefs(),
            log_finder: st.log_finder.prefs(),
            playback_speed: st.playback.speed,
        }
    }

    /// Set the panes' options to these.
    pub fn apply(&self, st: &mut AppState) {
        st.map.set_prefs(&self.map);
        st.view3d.set_prefs(&self.view3d);
        st.messages.set_prefs(&self.messages);
        st.params.set_prefs(&self.params);
        st.rows.set_prefs(&self.rows);
        st.xy.set_prefs(&self.xy);
        st.spectrum.set_prefs(&self.spectrum);
        st.pid_review.set_prefs(&self.pid_review);
        st.magfit.set_prefs(&self.magfit);
        st.log_finder.set_prefs(&self.log_finder);
        if crate::playback::SPEEDS.contains(&self.playback_speed) {
            st.playback.speed = self.playback_speed;
        }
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
