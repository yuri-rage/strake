//! Workspaces the user saves (Window → Save workspace…): the pane layout, and optionally
//! each plot's series. They are kept in `workspaces.ron` in the configuration folder,
//! beside the presets, and don't depend on a log: series are graph specs, as in presets,
//! and resolve against whichever log is open when the workspace is used.

use crate::layout::SavedTab;
use egui_dock::DockState;
use std::collections::BTreeMap;

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct SavedWorkspace {
    pub name: String,
    pub layout: DockState<SavedTab>,
    /// Each plot's series as a graph spec (`ATT.DesRoll ATT.Roll BAT.Curr:2`), by the plot's
    /// id in `layout`. None when saved without series: the open plots fill the layout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub series: Option<BTreeMap<u64, String>>,
}

impl SavedWorkspace {
    /// What the menu says about it.
    pub fn hint(&self) -> String {
        let plots = self.layout.iter_all_tabs().filter(|(_, t)| matches!(t, SavedTab::Plot { .. })).count();
        let s = if plots == 1 { "" } else { "s" };
        match &self.series {
            Some(series) => {
                let n: usize = series.values().map(|spec| expr::split_graph_spec(spec).len()).sum();
                format!("Saved layout with {plots} plot{s} and their series ({n} in all). Open plots are closed; Window → Plots reopens them")
            }
            None => format!("Saved layout with {plots} plot{s}; the open plots fill it"),
        }
    }
}

const FILE: &str = "workspaces.ron";

fn path() -> Option<std::path::PathBuf> {
    crate::presets::config_dir().map(|d| d.join(FILE))
}

/// The saved workspaces, or none if the file is missing or can't be read.
pub(crate) fn load() -> Vec<SavedWorkspace> {
    path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|s| parse(&s).ok()).unwrap_or_default()
}

fn parse(s: &str) -> Result<Vec<SavedWorkspace>, ron::error::SpannedError> {
    ron::from_str(s)
}

fn to_text(all: &[SavedWorkspace]) -> ron::Result<String> {
    ron::ser::to_string_pretty(all, ron::ser::PrettyConfig::default())
}

pub(crate) fn store(all: &[SavedWorkspace]) -> anyhow::Result<()> {
    let p = path().ok_or_else(|| anyhow::anyhow!("no configuration folder"))?;
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&p, to_text(all)?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_with_and_without_series() {
        let mut layout = DockState::new(vec![SavedTab::Plot { id: 3, title: "Roll".into() }]);
        layout.main_surface_mut().split_right(egui_dock::NodeIndex::root(), 0.7, vec![SavedTab::Map]);
        let all = vec![
            SavedWorkspace {
                name: "Attitude".into(),
                layout,
                series: Some(BTreeMap::from([(3, "ATT.DesRoll ATT.Roll".into())])),
            },
            SavedWorkspace { name: "Bare".into(), layout: DockState::new(vec![SavedTab::Info]), series: None },
        ];
        let text = to_text(&all).unwrap();
        assert_eq!(text.matches("series:").count(), 1, "no series is left out, not written as None");
        let back = parse(&text).unwrap();
        assert_eq!(back.len(), 2);
        assert_eq!(back[0].series.as_ref().unwrap()[&3], "ATT.DesRoll ATT.Roll");
        assert!(back[0].hint().contains("1 plot and their series (2 in all)"));
        assert!(back[1].series.is_none());
        assert_eq!(back[1].layout.iter_all_tabs().count(), 1);
    }
}
