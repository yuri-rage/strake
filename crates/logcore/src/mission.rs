//! Mission, fence and rally-point versions: a log can hold several of each (uploads before
//! and during flight, single items changed in flight). Each version is kept with the time
//! it took effect. Fence and rally items use MAVLink's mission-protocol commands
//! (`MAV_CMD_NAV_FENCE_*`, `MAV_CMD_NAV_RALLY_POINT`), as they travel over MAVLink.

use crate::MissionItem;
use std::collections::BTreeMap;

/// The three item lists a vehicle stores, as MAVLink's `MAV_MISSION_TYPE` numbers them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlanKind {
    Mission,
    Fence,
    Rally,
}

impl PlanKind {
    pub const ALL: [PlanKind; 3] = [PlanKind::Mission, PlanKind::Fence, PlanKind::Rally];

    pub fn label(self) -> &'static str {
        match self {
            PlanKind::Mission => "Mission",
            PlanKind::Fence => "Fence",
            PlanKind::Rally => "Rally points",
        }
    }

    /// For file names: `mission`, `fence`, `rally`.
    pub fn slug(self) -> &'static str {
        match self {
            PlanKind::Mission => "mission",
            PlanKind::Fence => "fence",
            PlanKind::Rally => "rally",
        }
    }

    /// From a MAVLink `mission_type` (0 mission, 1 fence, 2 rally).
    pub fn from_mav(t: u32) -> Option<PlanKind> {
        match t {
            0 => Some(PlanKind::Mission),
            1 => Some(PlanKind::Fence),
            2 => Some(PlanKind::Rally),
            _ => None,
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

/// MAVLink commands for fence and rally items.
pub mod cmd {
    pub const FENCE_RETURN_POINT: u32 = 5000;
    pub const FENCE_POLYGON_INCLUSION: u32 = 5001;
    pub const FENCE_POLYGON_EXCLUSION: u32 = 5002;
    pub const FENCE_CIRCLE_INCLUSION: u32 = 5003;
    pub const FENCE_CIRCLE_EXCLUSION: u32 = 5004;
    pub const RALLY_POINT: u32 = 5100;
}

/// Mission, fence and rally versions of one log.
#[derive(Debug, Clone, Default)]
pub struct Plans {
    lists: [Vec<Mission>; 3],
}

impl Plans {
    pub fn get(&self, kind: PlanKind) -> &[Mission] {
        &self.lists[kind.index()]
    }

    pub fn set(&mut self, kind: PlanKind, versions: Vec<Mission>) {
        self.lists[kind.index()] = versions;
    }

    /// The version of `kind` in effect at `t`, if one had been logged by then.
    pub fn at(&self, kind: PlanKind, t: f64) -> Option<usize> {
        if t.is_nan() {
            return None;
        }
        self.get(kind).partition_point(|m| crate::at_or_before(m.time, t)).checked_sub(1)
    }
}

/// An ArduPilot fence point (DataFlash `FNCE`) as a MAVLink fence item; `None` for entries
/// that aren't points (end of storage, the home circle).
pub fn fence_item(seq: u32, kind: u32, lat: f64, lon: f64, count: f64, radius: f64) -> Option<MissionItem> {
    // AC_PolyFenceType
    let (cmd, p1) = match kind {
        98 => (cmd::FENCE_POLYGON_INCLUSION, count),
        97 => (cmd::FENCE_POLYGON_EXCLUSION, count),
        92 | 94 => (cmd::FENCE_CIRCLE_INCLUSION, radius),
        93 | 96 => (cmd::FENCE_CIRCLE_EXCLUSION, radius),
        95 => (cmd::FENCE_RETURN_POINT, 0.0),
        _ => return None,
    };
    Some(MissionItem { seq, cmd, params: [p1, 0.0, 0.0, 0.0], lat, lon, alt: 0.0, frame: 0, scaled: true })
}

/// An ArduPilot rally point (DataFlash `RALY`) as a MAVLink rally item. Its altitude is
/// above home unless the flags give another frame.
pub fn rally_item(seq: u32, lat: f64, lon: f64, alt: f64, flags: u32) -> MissionItem {
    // RallyLocation flags: bit 2 = alt_frame_valid, bits 3-4 = Location::AltFrame.
    let frame = if flags & 0b100 != 0 {
        match (flags >> 3) & 0b11 {
            0 => 0,  // absolute: MAV_FRAME_GLOBAL
            3 => 10, // above terrain: MAV_FRAME_GLOBAL_TERRAIN_ALT
            _ => 3,  // above home (or origin): MAV_FRAME_GLOBAL_RELATIVE_ALT
        }
    } else {
        3
    };
    MissionItem { seq, cmd: cmd::RALLY_POINT, params: [0.0; 4], lat, lon, alt, frame, scaled: true }
}

/// One version of a mission, fence or rally list, in effect from `time` until the next.
#[derive(Debug, Clone, PartialEq)]
pub struct Mission {
    pub time: f64,
    /// By sequence number; item 0 is home on ArduPilot.
    pub items: Vec<MissionItem>,
}

/// A logged mission item: a DataFlash `CMD` row or a MAVLink `MISSION_ITEM(_INT)`.
#[derive(Debug, Clone)]
pub struct MissionRow {
    pub time: f64,
    /// Mission length when the source says (`CMD.CTot`).
    pub total: Option<u32>,
    /// The transfer the row belongs to, when the source marks them (MAVLink's
    /// `MISSION_COUNT` starts each upload or download: its time). Rows of different
    /// transfers are different bursts however close in time.
    pub transfer: Option<f64>,
    pub item: MissionItem,
}

/// Rows further apart than this start a new burst (a separate upload or edit).
const GAP_S: f64 = 2.0;

/// Group rows into versions. A burst that includes item 0 is a whole new list; one
/// without it changes items of the previous version. Bursts that leave the mission as it
/// was (ArduPilot logs the whole mission again, e.g. at arming) add no version.
pub fn versions(rows: Vec<MissionRow>) -> Vec<Mission> {
    versions_and_executed(rows).0
}

/// [`versions`], and the items logged as they were executed: before 4.6 (which logs those
/// as `MISE`), the firmware logged each mission item it started as a `CMD` row, the same
/// as an upload's. Those come alone or a few together, not from item 0, and change nothing.
pub fn versions_and_executed(mut rows: Vec<MissionRow>) -> (Vec<Mission>, Vec<(f64, u32)>) {
    rows.sort_by(|a, b| crate::time_cmp(a.time, b.time));
    let mut out: Vec<Mission> = Vec::new();
    let mut executed: Vec<(f64, u32)> = Vec::new();
    let mut prev: BTreeMap<u32, MissionItem> = BTreeMap::new();
    let mut i = 0;
    while i < rows.len() {
        let mut j = i + 1;
        let same_transfer = |a: &MissionRow, b: &MissionRow| match (a.transfer, b.transfer) {
            (Some(x), Some(y)) => x.to_bits() == y.to_bits(),
            _ => true,
        };
        while j < rows.len() && rows[j].time - rows[j - 1].time <= GAP_S && same_transfer(&rows[j - 1], &rows[j]) {
            j += 1;
        }
        let burst = &rows[i..j];
        // A burst replaces the whole list when it starts from item 0 and is more than an
        // update of item 0 alone: it has other items too, or says the list is 1 item long.
        // (Older firmware logs a lone item 0 when home moves; a GCS can rewrite item 0.)
        let total = burst.iter().rev().find_map(|r| r.total);
        let replaces = burst.iter().any(|r| r.item.seq == 0)
            && (burst.iter().any(|r| r.item.seq > 0) || total.is_some_and(|t| t <= 1));
        let mut items = if replaces { BTreeMap::new() } else { prev.clone() };
        for r in burst {
            items.insert(r.item.seq, r.item.clone());
        }
        if let Some(total) = total {
            items.retain(|seq, _| *seq < total);
        }
        if items != prev && !items.is_empty() {
            out.push(Mission { time: burst[0].time, items: items.values().cloned().collect() });
            prev = items;
        } else if !replaces && !out.is_empty() && burst.iter().all(|r| r.item.seq > 0) {
            executed.extend(burst.iter().map(|r| (r.time, r.item.seq)));
        }
        i = j;
    }
    (out, executed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mission_logged_again_with_nan_params_is_one_version() {
        let r = |t: f64, seq: u32| {
            let mut x = row(t, seq, 10.0, Some(2));
            x.item.params[3] = f64::NAN;
            x
        };
        let v = versions(vec![r(1.0, 0), r(1.1, 1), r(50.0, 0), r(50.1, 1)]);
        assert_eq!(v.len(), 1);
    }

    fn row(time: f64, seq: u32, alt: f64, total: Option<u32>) -> MissionRow {
        MissionRow {
            time,
            total,
            transfer: None,
            item: MissionItem { seq, cmd: 16, params: [0.0; 4], lat: 1.0, lon: 2.0, alt, frame: 3, scaled: true },
        }
    }

    #[test]
    fn items_executed_before_mise() {
        let mut rows: Vec<MissionRow> = (0..4).map(|s| row(10.0, s, 100.0, Some(4))).collect();
        // Started item 1, then 2 and 3 together (a waypoint and a DO command).
        rows.push(row(50.0, 1, 100.0, Some(4)));
        rows.extend([row(80.0, 2, 100.0, Some(4)), row(80.0, 3, 100.0, Some(4))]);
        let (v, ex) = versions_and_executed(rows);
        assert_eq!(v.len(), 1);
        assert_eq!(ex, [(50.0, 1), (80.0, 2), (80.0, 3)]);
    }

    #[test]
    fn uploads_edits_and_repeats() {
        let mut rows = Vec::new();
        // Mission at log start: 3 items.
        rows.extend((0..3).map(|s| row(10.0, s, 100.0, Some(3))));
        // The same mission logged again at arming: no new version.
        rows.extend((0..3).map(|s| row(60.0, s, 100.0, Some(3))));
        // One item changed in flight.
        rows.push(row(120.0, 2, 150.0, Some(3)));
        // A new, shorter mission uploaded.
        rows.extend((0..2).map(|s| row(200.0, s, 50.0, Some(2))));
        let v = versions(rows);
        assert_eq!(v.iter().map(|m| m.time).collect::<Vec<_>>(), [10.0, 120.0, 200.0]);
        assert_eq!(v[1].items.len(), 3);
        assert_eq!(v[1].items[2].alt, 150.0);
        assert_eq!(v[1].items[1].alt, 100.0, "unchanged items carry over");
        assert_eq!(v[2].items.len(), 2, "a new upload replaces, not merges");
    }

    #[test]
    fn lone_item_zero_updates_home_only() {
        let mut rows: Vec<_> = (0..4).map(|s| row(1.0 + s as f64 * 0.01, s, 10.0, Some(4))).collect();
        rows.push(row(50.0, 0, 99.0, Some(4))); // home moved
        rows.push(row(80.0, 0, 77.0, None)); // item 0 rewritten, length unknown
        rows.push(row(120.0, 0, 5.0, Some(1))); // replaced by a home-only list
        let v = versions(rows);
        assert_eq!(v.iter().map(|m| m.items.len()).collect::<Vec<_>>(), [4, 4, 4, 1]);
        assert_eq!((v[1].items[0].alt, v[1].items[3].alt), (99.0, 10.0));
        assert_eq!(v[2].items[0].alt, 77.0);
    }

    #[test]
    fn fence_and_rally_items() {
        let f = fence_item(0, 98, 1.0, 2.0, 4.0, 0.0).unwrap();
        assert_eq!((f.cmd, f.params[0]), (cmd::FENCE_POLYGON_INCLUSION, 4.0));
        assert_eq!(fence_item(1, 93, 1.0, 2.0, 0.0, 50.0).unwrap().params[0], 50.0);
        assert!(fence_item(2, 99, 0.0, 0.0, 0.0, 0.0).is_none(), "end of storage is not a point");
        assert_eq!(rally_item(0, 1.0, 2.0, 100.0, 0).frame, 3);
        assert_eq!(rally_item(0, 1.0, 2.0, 100.0, 0b100).frame, 0, "valid frame 0 = absolute");
        assert_eq!(rally_item(0, 1.0, 2.0, 100.0, 0b11100).frame, 10, "valid frame 3 = terrain");
    }

    #[test]
    fn slow_upload_is_one_version() {
        // Items arriving one per second (a slow link) are still one upload.
        let rows: Vec<_> = (0..5).map(|s| row(30.0 + s as f64, s, 80.0, None)).collect();
        assert_eq!(versions(rows).len(), 1);
    }

    /// Two uploads a second apart (a GCS sending a list, then a corrected one) are two
    /// versions when their transfers are marked, as `MISSION_COUNT` marks them in a .tlog.
    #[test]
    fn transfers_close_in_time_are_versions() {
        let r = |t: f64, seq: u32, alt: f64, transfer: f64| MissionRow {
            transfer: Some(transfer),
            ..row(t, seq, alt, Some(2))
        };
        let v =
            versions(vec![r(10.0, 0, 5.0, 9.9), r(10.1, 1, 5.0, 9.9), r(11.0, 0, 5.0, 10.9), r(11.1, 1, 7.0, 10.9)]);
        assert_eq!(v.len(), 2);
        assert_eq!((v[0].time, v[0].items[1].alt, v[1].time, v[1].items[1].alt), (10.0, 5.0, 11.0, 7.0));
        // Unmarked (DataFlash CMD rows): one burst, the later items standing.
        let unmarked = |t, seq, alt| row(t, seq, alt, Some(2));
        let v = versions(vec![
            unmarked(10.0, 0, 5.0),
            unmarked(10.1, 1, 5.0),
            unmarked(11.0, 0, 5.0),
            unmarked(11.1, 1, 7.0),
        ]);
        assert_eq!(v.len(), 1);
    }
}
