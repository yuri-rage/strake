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
    /// The XY plot's X expression and Y graph spec, saved with the series when the layout
    /// has an XY plot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xy: Option<(String, String)>,
    /// The custom series those use, so the workspace works where they aren't defined.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom: Vec<crate::custom::CustomDef>,
}

impl SavedWorkspace {
    /// What the menu says about it.
    pub fn hint(&self) -> String {
        let plots = self.layout.iter_all_tabs().filter(|(_, t)| matches!(t, SavedTab::Plot { .. })).count();
        let s = if plots == 1 { "" } else { "s" };
        match &self.series {
            Some(series) => {
                let n: usize = series.values().map(|spec| expr::split_graph_spec(spec).len()).sum();
                let xy = if self.xy.is_some() { ", and the XY plot's" } else { "" };
                format!("Saved layout with {plots} plot{s} and their series ({n} in all{xy}). Docked plots are closed (popped-out ones stay); Window → Plots reopens them")
            }
            None => format!("Saved layout with {plots} plot{s}; the open plots fill it"),
        }
    }
}

const FILE: &str = "workspaces.ron";

fn path() -> Option<std::path::PathBuf> {
    crate::presets::config_dir().map(|d| d.join(FILE))
}

/// The saved workspaces (none if there is no file yet), or why the file can't be read.
pub(crate) fn load() -> anyhow::Result<Vec<SavedWorkspace>> {
    match path() {
        Some(p) => read(&p),
        None => Ok(Vec::new()),
    }
}

fn read(p: &std::path::Path) -> anyhow::Result<Vec<SavedWorkspace>> {
    match std::fs::read_to_string(p) {
        Ok(s) => parse(&s).map_err(|e| anyhow::anyhow!("{} could not be read: {e}", p.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(anyhow::anyhow!("{}: {e}", p.display())),
    }
}

fn parse(s: &str) -> Result<Vec<SavedWorkspace>, ron::error::SpannedError> {
    ron::from_str(s)
}

fn to_text(all: &[SavedWorkspace]) -> ron::Result<String> {
    ron::ser::to_string_pretty(all, ron::ser::PrettyConfig::default())
}

/// Write the saved workspaces. A file that is there but can't be read (edited by hand, or
/// from a newer version) is never replaced: it would lose what it holds.
pub(crate) fn store(all: &[SavedWorkspace]) -> anyhow::Result<()> {
    let p = path().ok_or_else(|| anyhow::anyhow!("no configuration folder"))?;
    store_at(&p, all)
}

fn store_at(p: &std::path::Path, all: &[SavedWorkspace]) -> anyhow::Result<()> {
    read(p)?;
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    crate::util::write_atomic(p, to_text(all)?.as_bytes())?;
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
                series: Some(BTreeMap::from([(3, "ATT.DesRoll RollErr".into())])),
                xy: Some(("GPS.Lng".into(), "GPS.Lat RollErr".into())),
                custom: vec![crate::custom::CustomDef::new("RollErr", "ATT.DesRoll - ATT.Roll")],
            },
            SavedWorkspace {
                name: "Bare".into(),
                layout: DockState::new(vec![SavedTab::Info]),
                series: None,
                xy: None,
                custom: vec![],
            },
        ];
        let text = to_text(&all).unwrap();
        assert_eq!(text.matches("series:").count(), 1, "no series is left out, not written as None");
        assert_eq!(text.matches("xy:").count(), 1, "no XY plot is left out");
        assert_eq!(text.matches("custom:").count(), 1, "no custom series is left out");
        let back = parse(&text).unwrap();
        assert_eq!(back.len(), 2);
        assert_eq!(back[0].series.as_ref().unwrap()[&3], "ATT.DesRoll RollErr");
        assert_eq!(back[0].xy, Some(("GPS.Lng".into(), "GPS.Lat RollErr".into())));
        assert_eq!(back[0].custom[0].expr, "ATT.DesRoll - ATT.Roll");
        assert!(back[0].hint().contains("1 plot and their series (2 in all, and the XY plot's)"));
        assert!(back[1].series.is_none());
        assert_eq!(back[1].layout.iter_all_tabs().count(), 1);
    }

    #[test]
    fn an_unreadable_file_is_never_replaced() {
        let dir = std::env::temp_dir().join(format!("strake-workspaces-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = dir.join(FILE);
        let bare = || {
            vec![SavedWorkspace {
                name: "Bare".into(),
                layout: DockState::new(vec![SavedTab::Info]),
                series: None,
                xy: None,
                custom: vec![],
            }]
        };
        // No file yet: written.
        store_at(&p, &bare()).unwrap();
        assert_eq!(read(&p).unwrap().len(), 1);
        // Garbage: refused, and left as it was.
        std::fs::write(&p, "not a workspace").unwrap();
        assert!(read(&p).is_err());
        assert!(store_at(&p, &bare()).is_err());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "not a workspace");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
