//! The whole app driven as a user drives it, through egui's accessibility tree
//! (`egui_kittest`): open the test logs, plot, filter, switch workspaces, close. No window,
//! GPU or network; settings start at their defaults in a folder of the test run's own
//! (see `crate::dirs`).

use super::*;
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::Harness;
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn test_log(name: &str) -> PathBuf {
    crate::test_logs::dir().join("logs").join(name)
}

/// The app at a desktop window's size, opening `files` as the command line would.
fn app(files: Vec<PathBuf>) -> Harness<'static, App> {
    Harness::builder()
        .with_size(egui::vec2(1600.0, 1000.0))
        // egui_kittest's own check fails on egui_dock's splitters, which can't be named;
        // `all_named` checks everything else, at the points the tests choose.
        .with_accessibility_check(false)
        .build_eframe(move |cc| App::new(cc, files))
}

/// Every control on screen has a name, for screen readers and for these tests to find it
/// by. The dock's splitters (between panes) are egui_dock's and have none.
fn all_named(h: &Harness<'_, App>, place: &str) {
    let unnamed: Vec<String> = h.unnamed_widgets().into_iter().filter(|w| !w.starts_with("Splitter ")).collect();
    assert!(unnamed.is_empty(), "{place}: controls without a name:\n{}", unnamed.join("\n"));
}

/// Frames until `done` holds: logs load and series are read on other threads.
fn until(h: &mut Harness<'_, App>, what: &str, done: impl Fn(&App) -> bool) {
    let start = Instant::now();
    while !done(h.state()) {
        assert!(start.elapsed() < Duration::from_secs(60), "waited a minute for {what}");
        h.step();
        std::thread::sleep(Duration::from_millis(5));
    }
    frames(h, 3);
}

fn frames(h: &mut Harness<'_, App>, n: usize) {
    for _ in 0..n {
        h.step();
    }
}

fn loaded(n: usize) -> impl Fn(&App) -> bool {
    move |a: &App| a.st.logs.len() == n && a.st.loading.is_empty()
}

/// Opened with `files`, all of them read.
fn opened(files: &[&str]) -> Harness<'static, App> {
    let mut h = app(files.iter().map(|f| test_log(f)).collect());
    until(&mut h, "the logs to load", loaded(files.len()));
    h
}

/// Click the control named `label` (exactly), then let the app take it in.
fn click(h: &mut Harness<'_, App>, label: &str) {
    h.get_by_label(label).click();
    frames(h, 2);
}

/// Click the item named `label` (exactly, or with its shortcut after it) in the menu
/// opened last.
fn menu_item(h: &mut Harness<'_, App>, label: &str) {
    {
        let menus: Vec<_> = h.get_all_by_role(egui::accesskit::Role::Menu).collect();
        let menu = menus.last().unwrap_or_else(|| panic!("no menu open for {label}"));
        let item = menu
            .query_by_label(label)
            .or_else(|| menu.query_by(|n| n.label().is_some_and(|l| l.starts_with(label))))
            .unwrap_or_else(|| panic!("no {label} in the menu"));
        item.click();
    }
    frames(h, 2);
}

/// Open `pane` from Window → Panes (where it is a checkbox: ticking an open pane closes it).
fn open_pane(h: &mut Harness<'_, App>, title: &str) {
    let pane =
        PANES.iter().find(|(t, _, _)| *t == title).map(|(_, _, mk)| mk()).and_then(|t| Pane::from_tab(&t)).unwrap();
    if panes(h.state()).contains(&pane) {
        return;
    }
    click(h, "Window");
    menu_item(h, "Panes");
    menu_item(h, title);
    h.key_press(egui::Key::Escape);
    frames(h, 3);
    assert!(panes(h.state()).contains(&pane), "{title} opened");
}

/// Click `MSG.Field` in Fields (expanding the message first if need be): a plotted
/// field is marked "● Roll  [deg]", its message "ATT ●".
///
/// Holds the custom series lock meanwhile: another test setting definitions would add a
/// Custom section above the messages and move them between finding a row and clicking it.
fn click_field(h: &mut Harness<'_, App>, msg: &str, field: &str) {
    let _hold = crate::custom::test_hold();
    let is_field = move |l: &str| {
        let l = l.strip_prefix("● ").unwrap_or(l);
        l == field || l.starts_with(&format!("{field}  "))
    };
    if h.query_by(|n| n.label().is_some_and(|l| is_field(&l))).is_none() {
        let marked = format!("{msg} ●");
        h.get_by(|n| n.label().is_some_and(|l| l == msg || l == marked)).click();
        // Until the message has opened (it slides open over a few frames).
        let start = Instant::now();
        while h.query_by(|n| n.label().is_some_and(|l| is_field(&l))).is_none() {
            assert!(start.elapsed() < Duration::from_secs(60), "{msg} opened to list {field}");
            h.step();
        }
        frames(h, 6);
    }
    h.get_by(|n| n.label().is_some_and(|l| is_field(&l))).click();
    frames(h, 2);
}

/// Fields says what each message holds (beside its name only when Descriptions is ticked), and lists the records about the log
/// itself in a section of their own, closed at first.
#[test]
fn fields_describes_messages_and_sets_log_format_apart() {
    let mut h = opened(&["copter.bin"]);
    let about = |h: &Harness<'_, App>, label: &str| h.get_by_label(label).accesskit_node().description();
    assert_eq!(about(&h, "ATT").as_deref(), Some("Canonical vehicle attitude"));
    // Beside the name, it makes the row wider.
    let width = |h: &Harness<'_, App>| h.get_by_label("ATT").rect().width();
    let name_only = width(&h);
    click(&mut h, "Descriptions");
    frames(&mut h, 3);
    assert!(h.state().st.settings.field_descriptions && width(&h) > name_only + 40.0, "shown");
    let ctx = h.ctx.clone();
    h.state_mut().run(&ctx, palette::Cmd::FieldDescriptions);
    frames(&mut h, 3);
    assert_eq!(width(&h), name_only, "hidden again");
    assert!(h.query_by_label("FMTU").is_none(), "closed at first");
    h.get_by_label("Log format").scroll_to_me();
    frames(&mut h, 10);
    click(&mut h, "Log format");
    frames(&mut h, 20);
    assert!(h.query_by_label("FMTU").is_some() && h.query_by_label("MULT").is_some());
    // A filter opens it, as it does the messages it matches.
    click(&mut h, "Log format");
    frames(&mut h, 20);
    assert!(h.query_by_label("FMTU").is_none());
    h.state_mut().browser.filter = "FMTU".into();
    frames(&mut h, 20);
    assert!(h.query_by_label("FMTU").is_some(), "found by the filter");
}

/// Only plotted opens the messages the active plot uses and closes the rest; Collapse all
/// closes them all, those inside Log format too. The palette does the same through a filter.
#[test]
fn fields_folds_to_what_is_plotted() {
    let mut h = opened(&["copter.bin"]);
    // A message's first line says how many rows it has.
    let open = |h: &Harness<'_, App>| texts(h).iter().filter(|t| t.contains(" rows · ")).count();
    let settle = |h: &mut Harness<'_, App>| frames(h, 30);
    let enabled = |h: &Harness<'_, App>, l: &str| !h.get_by_label(l).accesskit_node().is_disabled();
    assert!(!enabled(&h, "Only plotted"), "nothing plotted");
    click(&mut h, "ANG");
    settle(&mut h);
    graph(&mut h, "ATT.Roll BARO[0].Alt");
    settle(&mut h);
    assert_eq!(open(&h), 1, "ANG");

    click(&mut h, "Only plotted");
    settle(&mut h);
    assert_eq!(open(&h), 2, "ATT and BARO[0]");
    assert!(h.query_by(|n| n.label().is_some_and(|l| l.starts_with("● Roll"))).is_some());

    click(&mut h, "Collapse all");
    settle(&mut h);
    assert_eq!(open(&h), 0);

    h.state_mut().browser.filter = "GPS".into();
    settle(&mut h);
    assert!(!enabled(&h, "Collapse all") && !enabled(&h, "Only plotted"), "the filter holds them open");
    let ctx = h.ctx.clone();
    h.state_mut().run(&ctx, palette::Cmd::Fields(crate::browser::Fold::OnlyPlotted));
    settle(&mut h);
    assert_eq!((h.state().browser.filter.as_str(), open(&h)), ("", 2));

    // Closed inside Log format as well, though it is not drawn while closed.
    h.get_by_label("Log format").scroll_to_me();
    settle(&mut h);
    click(&mut h, "Log format");
    settle(&mut h);
    h.get_by_label("FMTU").scroll_to_me();
    settle(&mut h);
    click(&mut h, "FMTU");
    settle(&mut h);
    let rows = |h: &Harness<'_, App>| texts(h).iter().filter(|t| t.contains(" rows")).count();
    let before = rows(&h);
    click(&mut h, "Log format");
    settle(&mut h);
    click(&mut h, "Collapse all");
    settle(&mut h);
    h.get_by_label("Log format").scroll_to_me();
    settle(&mut h);
    click(&mut h, "Log format");
    settle(&mut h);
    assert!(before > 0 && rows(&h) == 0, "{before} open before, {} after", rows(&h));

    // The same when a filter is typed and cleared before Log format is opened again.
    h.get_by_label("FMTU").scroll_to_me();
    settle(&mut h);
    click(&mut h, "FMTU");
    settle(&mut h);
    assert!(rows(&h) > 0);
    h.get_by_label("Log format").scroll_to_me();
    settle(&mut h);
    click(&mut h, "Log format");
    settle(&mut h);
    click(&mut h, "Collapse all");
    settle(&mut h);
    h.state_mut().browser.filter = "FMTU".into();
    settle(&mut h);
    h.state_mut().browser.filter.clear();
    settle(&mut h);
    h.get_by_label("FMTU").scroll_to_me();
    settle(&mut h);
    // (What the filter matched among the flight's messages stays open, as after any filter.)
    let n = h.state().st.logs[0].log.messages["FMTU"].len();
    let fmtu = texts(&h).iter().any(|t| *t == format!("{n} rows") || t.starts_with(&format!("{n} rows ·")));
    assert!(
        !fmtu,
        "FMTU closed after a filter: {:?}",
        texts(&h).iter().filter(|t| t.contains(" rows")).collect::<Vec<_>>()
    );
}

/// Every plot, in the dock and popped out.
fn plots(a: &App) -> Vec<&PlotTab> {
    a.dock
        .iter_all_tabs()
        .map(|(_, t)| t)
        .chain(a.popped.iter().map(|p| &p.tab))
        .filter_map(|t| if let Tab::Plot(p) = t { Some(&**p) } else { None })
        .collect()
}

/// The series of every plot, by expression.
fn series(a: &App) -> Vec<String> {
    plots(a).iter().flat_map(|p| p.series.iter().map(|s| s.expr.clone())).collect()
}

/// Every single-instance pane in the dock or popped out.
fn panes(a: &App) -> Vec<Pane> {
    a.dock.iter_all_tabs().map(|(_, t)| t).chain(a.popped.iter().map(|p| &p.tab)).filter_map(Pane::from_tab).collect()
}

/// The error notices so far.
fn errors(a: &App) -> Vec<String> {
    let new = a.st.notices.iter().filter(|n| n.1).map(|n| n.0.clone());
    new.chain(a.st.notice_log.iter().filter(|n| n.is_err).map(|n| n.text.clone())).collect()
}

/// Every test log opens with no error, and its name is in the window title and the
/// Fields pane.
#[test]
fn every_test_log_opens() {
    for path in crate::test_logs::logs() {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let mut h = opened(&[&name]);
        assert!(errors(h.state()).is_empty(), "{name}: {:?}", errors(h.state()));
        assert_eq!(h.state().st.logs[0].name, name);
        assert!(h.query_all_by_value(&name).next().is_some(), "{name} on screen");
        frames(&mut h, 5);
    }
}

/// Each built-in workspace, from the Window menu, arranges its panes; then every pane at
/// once, with each kind of log, draws without a panic.
#[test]
fn workspaces_and_every_pane() {
    for log in ["copter.bin", "plane.tlog", "copter-rcou.csv"] {
        let mut h = opened(&[log]);
        for ws in Workspace::ALL {
            click(&mut h, "Window");
            menu_item(&mut h, ws.label());
            frames(&mut h, 5);
            let a = h.state();
            assert_eq!(a.workspace, Some(ws), "{log}");
            let have = panes(a);
            for p in Pane::ALL.into_iter().filter(|&p| ws.contains(p)) {
                assert!(have.contains(&p), "{log}: {} has no {p:?}: {have:?}", ws.label());
            }
            assert!(!plots(a).is_empty() || ws == Workspace::Triage, "{log}: {} has a plot", ws.label());
            assert!(plots(a).len() >= ws.min_plots(), "{log}: {} has {} plots", ws.label(), plots(a).len());
            all_named(&h, &format!("{log}, {}", ws.label()));
        }
        // Every pane, opened from Window → Panes (each in front when opened).
        for (title, _, _) in PANES {
            open_pane(&mut h, title);
            all_named(&h, &format!("{log}, {title}"));
        }
        let n = panes(h.state()).len();
        assert_eq!(n, PANES.len(), "{log}: every pane open: {:?}", panes(h.state()));
        frames(&mut h, 10);
        assert!(errors(h.state()).is_empty(), "{log}: {:?}", errors(h.state()));
    }
}

/// A command clicked in the Mission pane puts the cursor where it was started, and is marked
/// on the map, which moves to it if it is out of view.
#[test]
fn a_mission_command_clicked() {
    // The centers of the selection's marks drawn on the map.
    fn marks(h: &Harness<'_, App>) -> Vec<egui::Pos2> {
        fn find(s: &egui::Shape, out: &mut Vec<egui::Pos2>) {
            match s {
                egui::Shape::Vec(v) => v.iter().for_each(|s| find(s, out)),
                egui::Shape::Rect(r) if r.fill == crate::map::SELECTED => out.push(r.rect.center()),
                _ => {}
            }
        }
        let mut out = Vec::new();
        h.output().shapes.iter().for_each(|s| find(&s.shape, &mut out));
        out
    }
    let mut h = opened(&["copter.bin"]);
    open_pane(&mut h, "Mission");
    assert!(marks(&h).is_empty(), "nothing selected");
    // With the pointer: the text is over the row, which takes the click.
    let press = |h: &mut Harness<'_, App>, label: &str| {
        let at = h.get_by_label(label).rect().center();
        for pressed in [true, false] {
            h.event(egui::Event::PointerMoved(at));
            h.event(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            frames(h, 2);
        }
    };
    press(&mut h, "NAV_TAKEOFF");
    let t = h.state().st.shared.cursor_t;
    assert!(t.is_some_and(|t| (t - 72.344).abs() < 0.01), "at the takeoff: {t:?}");
    assert_eq!(marks(&h).len(), 1);
    press(&mut h, "DO_CHANGE_SPEED");
    assert!(marks(&h).is_empty(), "a command without a location");
    // Looking somewhere else: the map comes to the command.
    h.state_mut().st.map.look_at(0.0, 0.0);
    frames(&mut h, 2);
    press(&mut h, "NAV_RETURN_TO_LAUNCH");
    assert!(marks(&h).is_empty());
    press(&mut h, "NAV_TAKEOFF");
    frames(&mut h, 2);
    let map = h.state().st.map.looking_at().expect("moved there");
    assert!((map.0 + 35.3633).abs() < 0.001 && (map.1 - 149.1652).abs() < 0.001, "{map:?}");
    click(&mut h, "Clear selection");
    assert!(marks(&h).is_empty(), "cleared");
    // By name, in the palette.
    let clear = |h: &mut Harness<'_, App>| {
        let all = h.state_mut().commands();
        all.into_iter().find(|e| e.label == "Clear the selected mission command").unwrap()
    };
    assert!(!clear(&mut h).enabled, "nothing to clear");
    press(&mut h, "NAV_TAKEOFF");
    assert_eq!(marks(&h).len(), 1);
    let (ctx, e) = (h.ctx.clone(), clear(&mut h));
    assert!(e.enabled);
    h.state_mut().run(&ctx, e.cmd);
    frames(&mut h, 2);
    assert!(marks(&h).is_empty(), "cleared from the palette");
}

/// The Mission pane's version, from its menu and from the palette. The table scrolls to the
/// command being flown in the version chosen, also one the version before doesn't have.
#[test]
fn a_mission_version_chosen() {
    use logcore::{Log, LogFormat, Mission, MissionItem, PlanKind};
    let item =
        |seq| MissionItem { seq, cmd: 16, params: [0.0; 4], lat: -35.0, lon: 149.0, alt: 20.0, frame: 3, scaled: true };
    let mission = |time, n| Mission { time, items: (0..n).map(item).collect() };
    let mut log = Log::new(LogFormat::DataFlashBin);
    log.plans.set(PlanKind::Mission, vec![mission(1.0, 5), mission(10.0, 200)]);
    log.mission_seq = vec![(20.0, 150)];
    let mut h = opened(&["copter.bin"]);
    open_pane(&mut h, "Mission");
    h.state_mut().st.logs[0].set_log(log);
    h.state_mut().st.shared.cursor_t = Some(30.0);
    let run = |h: &mut Harness<'_, App>, label: &str| {
        let ctx = h.ctx.clone();
        let all = h.state_mut().commands();
        let e = all.into_iter().find(|e| e.group == "Mission" && e.label.starts_with(label));
        h.state_mut().run(&ctx, e.unwrap_or_else(|| panic!("no {label}")).cmd);
        frames(h, 3);
    };
    run(&mut h, "Mission version: 1 of 2");
    assert!(h.query_by_label("5 items").is_some());
    h.get_by_label_contains("Mission version").click(); // the label has room for its caret
    frames(&mut h, 2);
    click(&mut h, "Follow cursor");
    frames(&mut h, 30);
    assert!(h.query_by_label("200 items").is_some());
    assert!(h.query_by_label("151").is_some(), "scrolled to the command being flown");
    run(&mut h, "Mission version: 1 of 2");
    run(&mut h, "Mission version: follow cursor");
    assert!(h.query_by_label("200 items").is_some());
}

/// Close log empties every pane; Reopen closed log brings it back with its series.
#[test]
fn close_and_reopen_a_log() {
    let mut h = opened(&["copter.bin"]);
    click_field(&mut h, "ATT", "Roll");
    until(&mut h, "ATT.Roll", |a| series(a) == ["ATT.Roll"]);
    click(&mut h, "File");
    menu_item(&mut h, "Close log");
    until(&mut h, "no log", |a| a.st.logs.is_empty());
    assert!(series(h.state()).is_empty());
    // Every pane draws with nothing open.
    for (title, _, _) in PANES {
        open_pane(&mut h, title);
    }
    click(&mut h, "File");
    menu_item(&mut h, "Reopen closed log");
    until(&mut h, "the log back", loaded(1));
    until(&mut h, "its series back", |a| series(a) == ["ATT.Roll"]);
}

/// Closing a log leaves a parameter comparison that isn't with it; closing the last one
/// clears the filter, whose modes the next log may not have.
#[test]
fn closing_logs_clears_only_what_was_theirs() {
    use crate::params::Compare;
    let mut h = opened(&["copter.bin", "rover.bin", "plane.bin"]);
    let ids: Vec<_> = h.state().st.logs.iter().map(|l| l.id).collect();
    let close = |h: &mut Harness<'_, App>, k: usize| {
        let a = h.state_mut();
        a.st.current = a.st.logs.iter().position(|l| l.id == ids[k]).unwrap();
        a.close_current_log();
        frames(h, 2);
    };
    h.state_mut().st.params.compare = Compare::Log(ids[1]);
    close(&mut h, 2);
    assert!(matches!(h.state().st.params.compare, Compare::Log(l) if l == ids[1]), "still open");
    close(&mut h, 1);
    assert!(matches!(h.state().st.params.compare, Compare::None), "closed");
    h.state_mut().st.params.compare = Compare::File("a.param".into(), Default::default(), 1);
    crate::time_filter::set_modes(&mut h.state_mut().st, vec!["LOITER".into()]);
    crate::time_filter::set_condition(&mut h.state_mut().st, "GPS.Status >= 3");
    close(&mut h, 0);
    assert!(matches!(h.state().st.params.compare, Compare::File(..)), "a file isn't a log's");
    assert!(h.state().st.shared.filter.is_empty());
    assert!(h.state().st.shared.condition_draft.0.text.is_empty());
}

/// New values are entered in Parameters, from the documented values and bits or as numbers,
/// and go in the .param file; closing the log forgets them.
#[test]
fn parameters_edited_for_a_param_file() {
    let mut h = opened(&["copter.bin"]);
    h.state_mut().bring_forward("Parameters");
    frames(&mut h, 2);
    let (id, vehicle) = (h.state().st.logs[0].id, h.state().st.logs[0].log.vehicle);
    let logged = |h: &Harness<'_, App>, n: &str| h.state().st.logs[0].log.params[n].value;
    h.state_mut().st.params.set_docs(
        vehicle,
        r#"<paramfile><param humanName="Frame Class" name="FRAME_CLASS" documentation="">
            <values><value code="1">Quad</value><value code="2">Hexa</value><value code="3">Octa</value></values></param>
        <param humanName="Log bitmask" name="LOG_BITMASK" documentation="">
            <bitmask><bit code="0">Fast Attitude</bit><bit code="21">Spare</bit></bitmask></param></paramfile>"#,
    );
    let list = |h: &mut Harness<'_, App>, name: &str| {
        h.state_mut().st.params.filter = name.into();
        frames(h, 3);
    };
    list(&mut h, "FRAME_CLASS");
    assert!(h.query_by_label("Edit FRAME_CLASS").is_none(), "off at first");
    let warned = |h: &Harness<'_, App>| texts(h).iter().any(|t| t.contains("Not sent to the vehicle"));
    click(&mut h, "Edit");
    frames(&mut h, 3);

    // A menu: every documented value, and one click sets it.
    click(&mut h, "Edit FRAME_CLASS");
    all_named(&h, "a parameter's editor");
    for v in ["1: Quad", "2: Hexa", "3: Octa"] {
        assert!(h.query_by_label(v).is_some(), "{v} offered");
    }
    click(&mut h, "2: Hexa");
    assert_eq!(h.state().st.params.edits.get(id, "FRAME_CLASS"), Some(2.0));
    assert!(h.query_by_label("3: Octa").is_none(), "closed by the choice");

    // A bitmask: its bits, those set without a description too, and it stays open.
    list(&mut h, "LOG_BITMASK");
    click(&mut h, "Edit LOG_BITMASK");
    let was = logged(&h, "LOG_BITMASK");
    let mask = was as i64;
    assert!(mask & (1 << 21) == 0 && mask & 2 != 0, "the test's bits: {mask}");
    frames(&mut h, 3);
    let place = |h: &Harness<'_, App>| h.get_by_label("bit 1: (not documented)").rect();
    let before = place(&h);
    click(&mut h, "bit 21: Spare");
    frames(&mut h, 3);
    assert_eq!(place(&h), before, "the bits stay put under the pointer");
    click(&mut h, "bit 1: (not documented)");
    assert_eq!(h.state().st.params.edits.get(id, "LOG_BITMASK"), Some((mask + (1 << 21) - 2) as f64));
    click(&mut h, "Undo change");
    assert_eq!(h.state().st.params.edits.get(id, "LOG_BITMASK"), None);
    h.key_press(egui::Key::Escape);
    frames(&mut h, 3);
    click(&mut h, "Edit LOG_BITMASK");
    frames(&mut h, 2);
    h.event(egui::Event::Text("4294967296".into()));
    frames(&mut h, 2);
    assert_eq!(h.state().st.params.edits.get(id, "LOG_BITMASK"), None, "more than it holds");
    assert!(texts(&h).iter().any(|t| t.contains("no change kept")), "and says so: {:?}", texts(&h));
    h.key_press(egui::Key::Escape);
    frames(&mut h, 3);

    // A number, typed.
    list(&mut h, "ATC_RAT_RLL_P");
    click(&mut h, "Edit ATC_RAT_RLL_P");
    frames(&mut h, 2);
    h.event(egui::Event::Text("0.2x".into()));
    frames(&mut h, 2);
    assert_eq!(h.state().st.params.edits.get(id, "ATC_RAT_RLL_P"), None, "not a number");
    h.key_press(egui::Key::Enter);
    frames(&mut h, 3);
    assert!(texts(&h).iter().any(|t| t.contains("Not a number")), "Enter keeps it open, with why: {:?}", texts(&h));
    h.key_press(egui::Key::Backspace);
    frames(&mut h, 2);
    h.key_press(egui::Key::Enter);
    frames(&mut h, 3);
    assert_eq!(h.state().st.params.edits.param_text(id), "ATC_RAT_RLL_P,0.2\nFRAME_CLASS,2\n");

    list(&mut h, "");
    assert!(!warned(&h), "no vehicle connected");
    h.state_mut().st.logs[0].live = Some(crate::live::Link::idle());
    frames(&mut h, 2);
    assert!(warned(&h));
    h.state_mut().st.logs[0].live = None;
    frames(&mut h, 2);
    click(&mut h, "Edited only (2)");
    frames(&mut h, 3);
    assert!(texts(&h).iter().any(|t| t.starts_with("2 of ")), "{:?}", texts(&h));
    // A row stays while its value is typed, though cleared it has none.
    click(&mut h, "New value of FRAME_CLASS: 2");
    h.key_press(egui::Key::Backspace);
    frames(&mut h, 3);
    assert_eq!(h.state().st.params.edits.get(id, "FRAME_CLASS"), None);
    assert!(h.query_by_label("3: Octa").is_some(), "still open");
    h.key_press(egui::Key::Escape);
    frames(&mut h, 4);
    assert!(texts(&h).iter().any(|t| t.starts_with("1 of ")), "{:?}", texts(&h));
    // With a vehicle connected, but nothing edited, there is nothing to warn of.
    h.state_mut().st.logs[0].live = Some(crate::live::Link::idle());
    frames(&mut h, 2);
    h.get_by_label_contains("Discard").click(); // the label has room for its caret
    frames(&mut h, 2);
    click(&mut h, "Discard all new values");
    frames(&mut h, 3);
    assert!(!warned(&h));
    h.state_mut().st.params.edits.set(id, "FRAME_CLASS", 1.0, Some(2.0));
    h.state_mut().close_current_log();
    frames(&mut h, 2);
    assert_eq!(h.state().st.params.edits.count(id), 0);
}

/// Edit… shows on the row under the pointer, and not for a pointer as high in another pane.
#[test]
fn edit_shows_on_the_row_pointed_at() {
    let mut h = opened(&["copter.bin"]);
    h.state_mut().bring_forward("Parameters");
    h.state_mut().st.params.edits.on = true;
    h.state_mut().st.params.filter = "ATC_RAT_RLL".into();
    frames(&mut h, 3);
    let offers = |h: &mut Harness<'_, App>, at: egui::Pos2| {
        h.hover_at(at);
        frames(h, 3);
        let edit =
            |s: &&egui::epaint::ClippedShape| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == "Edit…");
        h.output().shapes.iter().filter(edit).count()
    };
    let row = h.get_by_label("ATC_RAT_RLL_P").rect().center();
    assert_eq!(offers(&mut h, row), 1, "anywhere on the row");
    // The Fields pane, at the window's right.
    let beside = egui::pos2(h.ctx.content_rect().right() - 60.0, row.y);
    assert_eq!(offers(&mut h, beside), 0);
}

/// A live log's parameters are downloaded when asked: a bar stands in for the button
/// meanwhile, the command palette stops it, and a failure says why. A recorded log has nothing
/// to download from.
#[test]
fn a_live_logs_parameters_are_downloaded_on_request() {
    use crate::live::download::ParamsState;
    let mut h = opened(&["copter.tlog"]);
    h.state_mut().bring_forward("Parameters");
    frames(&mut h, 3);
    assert!(h.query_by_label("Download parameters").is_none());
    let link = crate::live::Link::idle();
    crate::live::lock(&link.rates).vehicle = Some((1, 1));
    let downloads = link.downloads.clone();
    h.state_mut().st.logs[0].live = Some(link);
    frames(&mut h, 3);
    let state = || crate::live::download_lock(&downloads).params.clone();
    let set = |h: &mut Harness<'_, App>, s: ParamsState| {
        crate::live::download_lock(&downloads).params = s;
        frames(h, 3);
    };
    assert_eq!(state(), ParamsState::Idle, "only when asked");
    click(&mut h, "Download parameters");
    frames(&mut h, 2);
    assert_eq!(state(), ParamsState::Wanted);
    assert!(h.query_by_label("Download parameters").is_none());
    let bar = |h: &Harness<'_, App>| {
        let bar = h.get_by_role(egui::accesskit::Role::ProgressIndicator);
        bar.accesskit_node().numeric_value().unwrap()
    };
    assert_eq!(bar(&h), 0.0, "from the click on");
    set(&mut h, ParamsState::Running { got: 4000, about: 16000 });
    assert_eq!(bar(&h), 25.0);
    set(&mut h, ParamsState::Running { got: 17000, about: 16000 });
    assert_eq!(bar(&h), 99.0, "larger than estimated");
    let id = h.state().st.logs[0].id;
    let ctx = h.ctx.clone();
    h.state_mut().run(&ctx, palette::Cmd::DownloadParams(id, false));
    frames(&mut h, 3);
    assert_eq!(state(), ParamsState::Idle);
    set(&mut h, ParamsState::Failed("no answer".into()));
    assert!(texts(&h).iter().any(|t| t == "Parameter download failed: no answer"));
    set(&mut h, ParamsState::Done);
    assert!(h.query_by_label("Refresh parameters").is_some());
}

/// Two logs at once: both listed, a series from each.
#[test]
fn two_logs_side_by_side() {
    let h = opened(&["copter.bin", "copter.tlog"]);
    let names: Vec<&str> = h.state().st.logs.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["copter.bin", "copter.tlog"]);
    assert!(errors(h.state()).is_empty(), "{:?}", errors(h.state()));
}

/// The text of every label on screen.
fn texts(h: &Harness<'_, App>) -> Vec<String> {
    h.get_all_by(|n| n.role() == egui::accesskit::Role::Label).filter_map(|n| n.accesskit_node().value()).collect()
}

/// Waits for a label starting with `start`: the analysis panes work on other threads.
fn shows(h: &mut Harness<'_, App>, start: &str) -> String {
    let t0 = Instant::now();
    loop {
        if let Some(t) = texts(h).into_iter().find(|t| t.starts_with(start)) {
            return t;
        }
        assert!(t0.elapsed() < Duration::from_secs(60), "no {start:?} after a minute: {:#?}", texts(h));
        h.step();
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The analysis panes show their results for the copter test log.
#[test]
fn analysis_panes_show_results() {
    let mut h = opened(&["copter.bin"]);
    click(&mut h, "Window");
    menu_item(&mut h, Workspace::Triage.label());
    assert_eq!(shows(&mut h, "ArduCopter V"), "ArduCopter V4.8.0-dev (37845fb8)");
    shows(&mut h, "01:35.978 (00:45.548 – 02:21.527)");

    click(&mut h, "Tools");
    menu_item(&mut h, "Spectrum / Filter Tool");
    shows(&mut h, "Roll (pre): 1000 Hz rate");

    click(&mut h, "Tools");
    menu_item(&mut h, "MAGFit");
    shows(&mut h, "Best match");

    click(&mut h, "Tools");
    menu_item(&mut h, "PID review");
    shows(&mut h, "Source: RATE");
    let errs = errors(h.state());
    assert!(errs.is_empty(), "{errs:?}");
}

/// A note's text plots the fields it names (a click on each link, again to take it off);
/// playback, set to pause at notes, stops at a note's start and selects it.
#[test]
fn note_links_plot_and_playback_pauses_at_notes() {
    let mut h = opened(&["copter.bin"]);
    let (t_min, id) = {
        let st = &mut h.state_mut().st;
        let t_min = st.logs[0].log.t_min;
        let mut n = crate::notes::Note::new(t_min + 30.0, t_min + 30.0, "");
        n.text = "Roll here: ATT.Roll vs `ATT.DesRoll - ATT.Roll`".into();
        let id = n.id;
        let l = &st.logs[0];
        assert!(st.notes.put(l, n), "kept");
        st.notes.select(Some(id));
        st.show_pane = Some("Notes");
        (t_min, id)
    };
    frames(&mut h, 3);
    all_named(&h, "a note with links");
    let before = series(h.state()).len();
    // (the link, not a button elsewhere that plots the same thing)
    let link = |h: &mut Harness<'_, App>| {
        h.get_by_role_and_label(egui::accesskit::Role::Link, "ATT.DesRoll - ATT.Roll").click();
        frames(h, 5);
    };
    link(&mut h);
    assert!(series(h.state()).iter().any(|e| e == "ATT.DesRoll - ATT.Roll"), "{:?}", series(h.state()));
    link(&mut h);
    assert_eq!(series(h.state()).len(), before, "taken off again");

    // Playback from 10 s before the note, at 50×, pausing at notes.
    {
        let st = &mut h.state_mut().st;
        st.notes.select(None);
        st.settings.pause_at_notes = true;
        st.playback.speed = 50.0;
        st.shared.cursor_t = Some(st.to_timeline(t_min + 20.0));
        st.playback.playing = true;
    }
    until(&mut h, "playback to pause", |a| !a.st.playback.playing);
    let st = &h.state().st;
    let at = st.to_log_time(st.shared.cursor_t.unwrap());
    assert!((at - (t_min + 30.0)).abs() < 1e-6, "stopped at the note: {at}");
    assert_eq!(st.notes.selected, Some(id));

    // Backward, from 10 s after it: it stops there too.
    {
        let st = &mut h.state_mut().st;
        st.notes.select(None);
        st.shared.cursor_t = Some(st.to_timeline(t_min + 40.0));
        crate::playback::start(st, true);
    }
    until(&mut h, "backward playback to pause", |a| !a.st.playback.playing);
    let st = &h.state().st;
    let at = st.to_log_time(st.shared.cursor_t.unwrap());
    assert!((at - (t_min + 30.0)).abs() < 1e-6, "stopped at the note going backward: {at}");
    assert_eq!(st.notes.selected, Some(id));
}

/// A new plot of `spec`, as the palette's `graph` makes.
fn graph(h: &mut Harness<'_, App>, spec: &str) {
    let ctx = h.ctx.clone();
    h.state_mut().run(&ctx, palette::Cmd::Graph(spec.into()));
    frames(h, 2);
    series_read(h);
}

/// Wait for the plots' series to be read, and the plots fitted to them. A worker reads the
/// fields, and until it has, a plot is drawn without them at a range of no meaning: how many
/// frames that takes depends on the computer.
fn series_read(h: &mut Harness<'_, App>) {
    let ctx = h.ctx.clone();
    until(h, "the series to be read", |a| {
        let ready = |s: &crate::state::SeriesSpec| a.st.log(s.log).is_none_or(|l| l.ready(&s.expr, &ctx));
        plots(a).iter().all(|p| p.series.iter().all(ready))
    });
}

/// Turn a plot's Auto Y on, whatever new plots start with: that is shared by all the tests,
/// and some turn it off.
fn auto_y_on(h: &mut Harness<'_, App>, id: u64) {
    h.state_mut().plot_mut(id).expect("open").set_auto_y(true);
    frames(h, 3);
}

/// A time in a note's text, as the plots' clock shows it, is a link that puts the cursor
/// there; one outside the log is shown, grayed.
#[test]
fn times_in_a_note_are_links() {
    let mut h = opened(&["copter.bin"]);
    let (written, want) = {
        let st = &mut h.state_mut().st;
        let t_min = st.logs[0].log.t_min;
        let want = st.to_timeline(t_min + 45.0);
        let written = st.clock().fmt(want);
        let mut n = crate::notes::Note::new(t_min + 30.0, t_min + 30.0, "");
        n.text = format!("Roll wobbles at {written}, not boot:999999.");
        let id = n.id;
        assert!(st.notes.put(&st.logs[0], n), "kept");
        st.notes.select(Some(id));
        st.show_pane = Some("Notes");
        (written, want)
    };
    frames(&mut h, 3);
    assert!(written.contains(':'), "the clock writes minutes and seconds: {written}");
    h.get_by_role_and_label(egui::accesskit::Role::Link, &written).click();
    frames(&mut h, 3);
    let at = h.state().st.shared.cursor_t.expect("a cursor");
    assert!((at - want).abs() < 0.001, "{at} vs {want}");
    let outside = h.get_by_role_and_label(egui::accesskit::Role::Link, "boot:999999");
    assert!(outside.accesskit_node().is_disabled(), "outside the log");
    all_named(&h, "a note with times");
}

/// A note keeps the active plot and the time it shows as its view, and shows it again in
/// another plot: the same series and title, at the time kept.
#[test]
fn a_note_keeps_and_shows_a_view() {
    let mut h = opened(&["copter.bin"]);
    let t_min = {
        let st = &mut h.state_mut().st;
        let t_min = st.logs[0].log.t_min;
        let mut n = crate::notes::Note::new(t_min + 30.0, t_min + 30.0, "");
        n.text = "The roll".into();
        let id = n.id;
        assert!(st.notes.put(&st.logs[0], n), "kept");
        st.notes.select(Some(id));
        st.show_pane = Some("Notes");
        t_min
    };
    frames(&mut h, 3);
    // A plot of two series, zoomed to 20–40 s.
    graph(&mut h, "ATT.Roll ATT.DesRoll");
    let (a, b) = (h.state().st.to_timeline(t_min + 20.0), h.state().st.to_timeline(t_min + 40.0));
    h.state_mut().st.shared.zoom(Some((a, b)));
    until(&mut h, "the plot to draw", |a| a.st.shared.view_x.is_some() && a.st.shared.zoom_to.is_none());
    let title = plots(h.state()).last().unwrap().title.clone();
    click(&mut h, "Keep the active plot");
    let view = h.state().selected_note().and_then(|s| s.note.view).expect("a view kept");
    assert_eq!(view.plot, "ATT.Roll ATT.DesRoll");
    assert_eq!(view.title, title);
    let (x0, x1) = view.x.unwrap();
    assert!((x0 - (t_min + 20.0)).abs() < 0.5 && (x1 - (t_min + 40.0)).abs() < 0.5, "{x0} {x1}");
    all_named(&h, "a note with a view");

    // Elsewhere, another plot: the view replaces its series and zooms back.
    graph(&mut h, "BAT.Volt");
    h.state_mut().st.shared.zoom(Some((a + 100.0, b + 100.0)));
    frames(&mut h, 5);
    h.get_by_role_and_label(egui::accesskit::Role::Link, &title).click();
    until(&mut h, "the view's time", |a| a.st.shared.zoom_to.is_none());
    let app = h.state();
    let active = app.st.shared.active_plot.unwrap();
    let tab = plots(app).into_iter().find(|p| p.id == active).unwrap();
    assert_eq!(tab.graph_spec(), "ATT.Roll ATT.DesRoll");
    assert_eq!(tab.title, title);
    let (va, vb) = app.st.shared.view_x.unwrap();
    assert!((va - a).abs() < 0.5 && (vb - b).abs() < 0.5, "{va} {vb} vs {a} {b}");
}

/// A saved workspace deleted by mistake comes back in its place.
#[test]
fn deleting_a_workspace_can_be_undone() {
    let mut h = opened(&["rover.bin"]);
    let a = h.state_mut();
    a.saved_workspaces.clear();
    for name in ["one", "two", "three"] {
        a.save_workspace(name, false);
    }
    let names = |a: &App| a.saved_workspaces.iter().map(|w| w.name.clone()).collect::<Vec<_>>();
    a.delete_saved_workspace(1);
    assert_eq!(names(a), ["one", "three"]);
    a.undo_delete_workspace();
    assert_eq!(names(a), ["one", "two", "three"]);
    // One saved since under its name is kept.
    a.delete_saved_workspace(0);
    a.save_workspace("one", false);
    a.undo_delete_workspace();
    assert_eq!(names(a), ["two", "three", "one"]);
}

/// Close all logs, and Reopen, bring every log back with its series.
#[test]
fn close_all_and_reopen() {
    let mut h = opened(&["copter.bin", "rover.bin"]);
    click_field(&mut h, "ATT", "Roll");
    until(&mut h, "ATT.Roll", |a| series(a) == ["ATT.Roll"]);
    click(&mut h, "File");
    menu_item(&mut h, "Close all logs");
    until(&mut h, "no log", |a| a.st.logs.is_empty());
    assert!(series(h.state()).is_empty());
    assert!(!h.state().st.can_reload_tlogs());
    click(&mut h, "File");
    menu_item(&mut h, "Reopen 2 closed logs");
    until(&mut h, "both back", loaded(2));
    until(&mut h, "the series back", |a| series(a) == ["ATT.Roll"]);
    let names: Vec<&str> = h.state().st.logs.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["copter.bin", "rover.bin"]);
}

/// `cursor` and `measure` in the palette read times as the plots' clock shows them, and
/// place the cursor and the ruler there.
#[test]
fn cursor_and_measure_at_typed_times() {
    let mut h = opened(&["copter.bin"]);
    let line = |h: &Harness<'_, App>, q: &str| h.state().typed_time(q).expect("a time command");
    let e = line(&h, "measure 100 +2.5s");
    let palette::Cmd::Measure(a, b) = e.cmd else { panic!("{}", e.label) };
    assert_eq!((a, b), (100.0, 102.5));
    // (as while following a live log, which would move the view on at once)
    h.state_mut().st.shared.following = true;
    h.state_mut().measure(a, b);
    frames(&mut h, 3);
    assert!(!h.state().st.shared.following, "measure stops following");
    assert_eq!(h.state().st.shared.ruler, Some((100.0, Some(102.5))));
    let (lo, hi) = h.state().st.shared.view_x.expect("plots drawn");
    assert!(lo <= 100.0 && hi >= 102.5, "the span is in view: {lo}..{hi}");
    // On the UTC clock, a time of day; a readout reads back to its time.
    h.state_mut().st.settings.clock = crate::clock::ClockMode::Utc;
    let shown = h.state().st.clock().fmt(150.0);
    let palette::Cmd::Cursor(t) = line(&h, &format!("cursor {shown}")).cmd else { panic!("{shown}") };
    // (the readout shows milliseconds: it reads back to within half of one)
    assert!((t - 150.0).abs() <= 0.0005, "{shown} reads {t}");
    // A boot time on the UTC clock, with its prefix; and a time it can't read.
    let palette::Cmd::Cursor(t) = line(&h, "cursor boot: 12:00").cmd else { panic!() };
    assert_eq!(t, 720.0);
    h.state_mut().st.shared.following = true;
    h.state_mut().place_cursor(t);
    frames(&mut h, 3);
    assert_eq!(h.state().st.shared.cursor_t, Some(720.0));
    assert!(!h.state().st.shared.following, "cursor stops following");
    assert!(!line(&h, "cursor soon").enabled);
    assert!(!line(&h, "measure 100").enabled, "two times needed");
}

/// `goto` with two times zooms the plots to exactly that range, and leaves the ruler alone;
/// with one it places the cursor.
#[test]
fn goto_with_two_times_zooms_to_the_range() {
    let mut h = opened(&["copter.bin"]);
    let line = |h: &Harness<'_, App>, q: &str| h.state().typed_time(q).expect("a time command");
    assert!(matches!(line(&h, "goto 100").cmd, palette::Cmd::Cursor(t) if t == 100.0));
    for q in ["goto 100 110", "goto 100 +10s", "goto 110 100"] {
        let e = line(&h, q);
        assert!(matches!(e.cmd, palette::Cmd::Range(a, b) if (a, b) == (100.0, 110.0)), "{q}: {}", e.label);
    }
    h.state_mut().st.shared.following = true;
    h.state_mut().st.shared.cursor_t = Some(50.0);
    h.state_mut().st.shared.ruler = Some((20.0, Some(30.0)));
    h.state_mut().goto_range(100.0, 110.0);
    frames(&mut h, 3);
    let shared = &h.state().st.shared;
    assert!(!shared.following, "goto stops following");
    let (lo, hi) = shared.view_x.expect("plots drawn");
    assert!((lo - 100.0).abs() < 1e-6 && (hi - 110.0).abs() < 1e-6, "no margin: {lo}..{hi}");
    assert_eq!(shared.cursor_t, Some(100.0), "moved into the range");
    assert_eq!(shared.ruler, Some((20.0, Some(30.0))));
    // A cursor already in the range stays.
    h.state_mut().goto_range(120.0, 90.0);
    assert_eq!(h.state().st.shared.zoom_to, Some((90.0, 120.0)), "put in order");
    assert_eq!(h.state().st.shared.cursor_t, Some(100.0));
    assert!(!line(&h, "goto 100 100").enabled);
    assert!(!line(&h, "goto 100 soon").enabled);
    assert!(!line(&h, "goto").enabled);
}

/// The controls above and below the plots work from the palette too.
#[test]
fn the_palette_runs_the_plots_controls() {
    let mut h = opened(&["copter.bin"]);
    click_field(&mut h, "ATT", "Roll");
    until(&mut h, "ATT.Roll", |a| series(a) == ["ATT.Roll"]);
    click_field(&mut h, "ATT", "Pitch");
    until(&mut h, "both", |a| series(a) == ["ATT.Roll", "ATT.Pitch"]);
    let run = |h: &mut Harness<'_, App>, label: &str| {
        let e = h.state_mut().commands().into_iter().find(|e| e.label == label);
        let e = e.unwrap_or_else(|| panic!("no line {label:?}"));
        assert!(e.enabled, "{label}: {:?}", e.why);
        let ctx = h.ctx.clone();
        h.state_mut().run(&ctx, e.cmd);
        frames(h, 2);
    };
    let axes = |h: &Harness<'_, App>| plots(h.state())[0].series.iter().map(|s| s.axis).collect::<Vec<_>>();
    run(&mut h, "Axes: Separate every series");
    assert_eq!(axes(&h), [0, 1]);
    run(&mut h, "Axes: Combine all into one axis");
    assert_eq!(axes(&h), [0, 0]);
    run(&mut h, "Turn Auto Y off");
    assert!(!plots(h.state())[0].auto_y());
    run(&mut h, "Turn Auto Y on (fit the values in view)");
    assert!(plots(h.state())[0].auto_y());
    run(&mut h, "Clear");
    assert!(series(h.state()).is_empty());
    run(&mut h, "Undo clear");
    assert_eq!(series(h.state()), ["ATT.Roll", "ATT.Pitch"]);
    run(&mut h, "Filter: only mode LOITER");
    assert_eq!(h.state().st.shared.filter.modes, ["LOITER"]);
    run(&mut h, "Filter: clear modes (all modes)");
    assert!(h.state().st.shared.filter.modes.is_empty());
    // MAVExplorer's condition, typed; one naming a field the log lacks is refused.
    assert!(!h.state_mut().typed("condition NOPE.X > 0").unwrap().enabled);
    let e = h.state_mut().typed("condition ATT.Roll > 0").unwrap();
    let ctx = h.ctx.clone();
    h.state_mut().run(&ctx, e.cmd);
    frames(&mut h, 2);
    assert_eq!(h.state().st.shared.filter.condition, "ATT.Roll > 0");
    run(&mut h, "Filter: clear condition");
    assert!(h.state().st.shared.filter.is_empty());
    let shown = h.state().st.settings.show_events;
    run(&mut h, if shown { "Hide events on the plots" } else { "Show events on the plots" });
    assert_eq!(h.state().st.settings.show_events, !shown);
}

/// With no log or video, the palette's lines that need one are gray and say why; with
/// nothing typed, its key line offers no Tab (Tab would take a command far down the list).
#[test]
fn palette_lines_that_cant_run_say_why() {
    let mut h = app(Vec::new());
    frames(&mut h, 2);
    let cmds = h.state_mut().commands();
    for (start, why) in [
        ("Place the cursor at a time", "Open a log first"),
        ("Close log", "Open a log first"),
        ("Start the video overlay from", "Open a video first"),
        ("Add a Map widget", "Open a video first"),
        ("the video's sound", "Open a video first"),
    ] {
        let e = cmds.iter().find(|e| e.label.contains(start)).unwrap_or_else(|| panic!("{start}"));
        assert!(!e.enabled, "{start}");
        assert_eq!(e.why.as_deref(), Some(why), "{start}");
    }
    h.state_mut().palette.show();
    frames(&mut h, 2);
    let keys = shows(&mut h, "↑↓ choose");
    assert_eq!(keys, "↑↓ choose · Enter run · Esc close");
}

/// A video opened beside a log: synced through the pane's own controls (a frame of the
/// video at the cursor), it then follows the cursor, and is remembered for the log.
#[test]
fn video_syncs_and_follows_the_cursor() {
    let dir = std::env::temp_dir().join(format!("strake-gui-video-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let Some(video) = crate::video::test_video(&dir) else {
        eprintln!("ffmpeg not found: the Video pane not tested");
        return;
    };
    let mut h = opened(&["copter.bin"]);
    {
        let ctx = h.ctx.clone();
        crate::video::open(&ctx, &mut h.state_mut().st, &video);
    }
    frames(&mut h, 3);
    let shown = |a: &App| a.st.video.player.as_ref().and_then(|p| p.shown().frame.as_ref().map(|f| f.t));
    until(&mut h, "a first frame", |a| shown(a).is_some());
    all_named(&h, "the Video pane");
    // Sync: video 2.0 s is the moment at log time 100 s.
    click(&mut h, "Sync…");
    assert!(h.state().st.video.syncing);
    for _ in 0..2 {
        click(&mut h, "+1 s");
    }
    let lt = h.state().st.logs[0].log.t_min + 100.0;
    h.state_mut().st.shared.cursor_t = Some(h.state().st.to_timeline(lt));
    frames(&mut h, 2);
    click(&mut h, "Sync: this frame is at the cursor");
    let st = &h.state().st;
    assert!(!st.video.syncing);
    assert!((st.video.start - (lt - 2.0)).abs() < 1e-9, "{}", st.video.start);
    let link = &st.settings.video_links[0];
    assert_eq!((&link.video, link.synced), (&video, true));
    assert!(link.key.is_some() && link.key == st.notes.key(st.logs[0].id), "kept by the flight");
    // Following: 1.25 s into the video shows the frame starting at 1.2 s.
    let at = h.state().st.to_timeline(lt - 2.0 + 1.25);
    h.state_mut().st.shared.cursor_t = Some(at);
    until(&mut h, "the frame at the cursor", |a| shown(a).is_some_and(|t| (t - 1.2).abs() < 1e-6));
    // The overlay drawn over the picture (not the pane around it), with a widget of each kind.
    {
        let o = &mut h.state_mut().st.settings.video_overlay;
        o.on = true;
        o.widgets = (0..crate::video::overlay::KINDS.len()).map(crate::video::overlay::new_widget).collect();
    }
    frames(&mut h, 3);
    let shown = h.state().st.video.shown.expect("the video shown");
    assert!(shown.height() > 50.0);
    assert!((shown.width() / shown.height() - 16.0 / 9.0).abs() < 0.02, "the picture's shape: {shown:?}");
    // Editing: a widget is selected by clicking it on the video, and set up in the panel
    // beside it; sent to the back, and the change undone; Done ends it.
    click(&mut h, "Overlay    ");
    menu_item(&mut h, "Edit layout");
    assert!(h.state().st.video.edit.on);
    click(&mut h, "Overlay Speed");
    assert_eq!(h.state().st.video.edit.selected, Some(3));
    let steps = h.state().st.video.edit.steps().0;
    // In a small pane the options scroll: brought into view (the scroll is animated).
    h.get_by_label("To back").scroll_to_me();
    frames(&mut h, 40);
    click(&mut h, "To back");
    frames(&mut h, 2);
    assert_eq!(h.state().st.video.edit.steps().0, steps + 1, "a step to undo");
    // And by its key, from the back to the front and back again.
    h.key_press_modifiers(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::CloseBracket);
    frames(&mut h, 2);
    assert_eq!(h.state().st.video.edit.selected, Some(11), "to the front by its key");
    h.key_press_modifiers(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::OpenBracket);
    frames(&mut h, 2);
    let titles = |h: &Harness<'_, App>| -> Vec<String> {
        h.state().st.settings.video_overlay.widgets.iter().map(|w| w.title()).collect()
    };
    assert_eq!(titles(&h)[0], "Speed", "{:?} {:?}", titles(&h), h.state().st.video.edit.selected);
    assert_eq!(h.state().st.video.edit.selected, Some(0));
    all_named(&h, "editing the video overlay");
    // Each of the three moves is a step to undo.
    for (k, at) in [(1, 11), (2, 0), (3, 3)] {
        click(&mut h, "Undo");
        frames(&mut h, 2);
        assert_eq!(titles(&h)[at], "Speed", "undo {k}: {:?}", titles(&h));
    }
    // Under a dialog its keys are the dialog's: Delete deletes no widget, and Escape closes
    // the dialog, not the editing.
    let (n, sel) = (titles(&h).len(), h.state().st.video.edit.selected);
    assert!(sel.is_some());
    click(&mut h, "File");
    menu_item(&mut h, "Connect…");
    assert!(h.state().connect.is_some());
    for k in [egui::Key::Delete, egui::Key::ArrowLeft, egui::Key::Escape] {
        h.key_press(k);
        frames(&mut h, 3);
    }
    assert!(h.state().connect.is_none(), "Escape closed the dialog");
    assert_eq!(titles(&h).len(), n, "no widget deleted");
    assert!(h.state().st.video.edit.on && h.state().st.video.edit.selected == sel, "still editing");
    // Ctrl+Shift+Z redoes (Ctrl+Z, matched with Shift held too, once took it as an undo).
    let (u, r) = h.state().st.video.edit.steps();
    h.key_press_modifiers(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::Z);
    frames(&mut h, 2);
    assert_eq!(h.state().st.video.edit.steps(), (u + 1, r - 1), "one step redone");
    // Shift+→ nudges ten pixels, not one.
    click(&mut h, "Overlay Speed");
    let i = h.state().st.video.edit.selected.expect("Speed selected");
    let x = h.state().st.settings.video_overlay.widgets[i].rect[0];
    h.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::ArrowRight);
    frames(&mut h, 2);
    // (in the picture as drawn now, beside the editing panel)
    let w = h.state().st.video.shown.expect("the video shown").width();
    let dx = (h.state().st.settings.video_overlay.widgets[i].rect[0] - x) * w;
    assert!((dx - 10.0).abs() < 0.5, "moved {dx} px");
    // Two, the second added by Shift+click, grouped by Ctrl+G; the group entered from the
    // panel, and left by Escape (the selection cleared first).
    let n = titles(&h).len();
    h.get_by_label("Overlay Time").click_modifiers(egui::Modifiers::SHIFT);
    frames(&mut h, 2);
    assert_eq!(h.state().st.video.edit.selection().len(), 2);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::G);
    frames(&mut h, 2);
    assert_eq!(titles(&h).len(), n - 1);
    assert!(titles(&h).contains(&"Group of 2".to_string()), "{:?}", titles(&h));
    h.get_by_label("Edit its widgets").scroll_to_me();
    frames(&mut h, 40);
    click(&mut h, "Edit its widgets");
    assert_eq!(h.state().st.video.edit.inside.len(), 1);
    click(&mut h, "Overlay Speed");
    all_named(&h, "editing a group of the video overlay");
    h.key_press(egui::Key::Escape);
    frames(&mut h, 2);
    assert!(h.state().st.video.edit.selection().is_empty() && h.state().st.video.edit.inside.len() == 1);
    h.key_press(egui::Key::Escape);
    frames(&mut h, 2);
    assert!(h.state().st.video.edit.on && h.state().st.video.edit.inside.is_empty(), "left the group");
    // A script Strake didn't write isn't run until it is allowed, in the window that shows it.
    let code = "const v = field('GPS.Spd'); option('Size', 3); function draw(c) { c.fillText('x', 9, 9); }";
    let mut w = crate::video::overlay::new_widget(crate::video::overlay::SCRIPT);
    w.kind =
        crate::video::overlay::Kind::Script { name: "Theirs".into(), code: code.into(), options: Default::default() };
    let i = {
        let ws = &mut h.state_mut().st.settings.video_overlay.widgets;
        ws.push(w);
        ws.len() - 1
    };
    h.state_mut().st.video.edit.select(Some(i));
    frames(&mut h, 3);
    assert!(h.query_by_label("Size").is_none(), "its options aren't asked for");
    h.get_by_label("Review script…").scroll_to_me();
    frames(&mut h, 40);
    click(&mut h, "Review script…");
    frames(&mut h, 3);
    assert!(!h.state().st.settings.overlay_scripts.has(code));
    all_named(&h, "reviewing a script");
    click(&mut h, "Allow this script to run");
    frames(&mut h, 3);
    assert!(h.state().st.settings.overlay_scripts.has(code));
    let _ = h.get_by_label("Size");
    assert!(h.query_by_label("Allow this script to run").is_none());
    h.state_mut().st.video.edit.script = false;
    frames(&mut h, 2);
    click(&mut h, "Done");
    assert!(!h.state().st.video.edit.on && h.state().st.video.edit.selected.is_none());
    click(&mut h, "Export…");
    let _ = h.get_by_label("Export video…");
    let says = |h: &Harness<'_, App>, start: &str| texts(h).iter().any(|t| t.starts_with(start));
    assert!(says(&h, "The overlay is drawn"));
    h.state_mut().st.settings.video_overlay.on = false;
    frames(&mut h, 2);
    assert!(says(&h, "The overlay draws nothing"), "the panel says the export is the video alone");
    let errs = errors(h.state());
    assert!(errs.is_empty(), "{errs:?}");
    drop(h);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Ticking a checkbox in a menu leaves the menu open, for the next checkbox or an item.
#[test]
fn menu_checkboxes_keep_the_menu_open() {
    let mut h = opened(&["copter.bin"]);
    {
        let st = &mut h.state_mut().st;
        let t = st.logs[0].log.t_min + 30.0;
        let l = &st.logs[0];
        let mut n = crate::notes::Note::new(t, t, "");
        n.text = "a note".into();
        assert!(st.notes.put(l, n), "kept");
        st.notes.in_exports = false;
        st.notes.in_anonymized = false;
    }
    frames(&mut h, 3);
    let menus = |h: &Harness<'_, App>| h.get_all_by_role(egui::accesskit::Role::Menu).count();

    // File → Export: both notes choices, one after the other.
    let closed = menus(&h); // (the menu bar)
    click(&mut h, "File");
    menu_item(&mut h, "Export");
    let open = menus(&h);
    menu_item(&mut h, "Include notes (1) in slices");
    assert_eq!(menus(&h), open, "still open after the first checkbox");
    menu_item(&mut h, "Include note when anonymizing");
    let st = &h.state().st;
    assert!(st.notes.in_exports && st.notes.in_anonymized);
    assert_eq!(menus(&h), open, "still open after the second");
    // Escape closes a level at a time: Export, then File.
    for _ in 0..2 {
        h.key_press(egui::Key::Escape);
        frames(&mut h, 3);
    }
    assert_eq!(menus(&h), closed, "Escape closes them");

    // Window → Panes: two closed panes, one after the other.
    let pane =
        |title: &str| PANES.iter().find(|(t, _, _)| *t == title).and_then(|(_, _, mk)| Pane::from_tab(&mk())).unwrap();
    let shut: Vec<&str> =
        PANES.iter().map(|(t, _, _)| *t).filter(|t| !panes(h.state()).contains(&pane(t))).take(2).collect();
    assert_eq!(shut.len(), 2, "two panes start closed");
    click(&mut h, "Window");
    menu_item(&mut h, "Panes");
    for t in &shut {
        menu_item(&mut h, t);
    }
    let have = panes(h.state());
    assert!(shut.iter().all(|t| have.contains(&pane(t))), "{shut:?} open: {have:?}");
}

/// Enter in Connect's address field connects only to an address that is one: otherwise the
/// dialog stays, saying why.
#[test]
fn connect_enter_on_a_bad_address_keeps_the_dialog() {
    let mut h = app(Vec::new());
    frames(&mut h, 3);
    click(&mut h, "File");
    menu_item(&mut h, "Connect…");
    let dlg = h.state_mut().connect.as_mut().expect("the Connect dialog");
    dlg.kind = LinkKind::Udp;
    dlg.udp_addr = "no port here".into();
    frames(&mut h, 2);
    h.get_by_role(egui::accesskit::Role::TextInput).click();
    frames(&mut h, 2);
    h.key_press(egui::Key::Enter);
    frames(&mut h, 3);
    assert!(h.state().connect.is_some(), "the dialog stays open");
    assert!(h.state().st.logs.is_empty(), "nothing connected");
}

/// A time typed after cursor, goto or measure gets no field or function completions,
/// whatever its unit (`s` would otherwise offer SIM, sin(x), …).
#[test]
fn time_commands_get_no_expression_completions() {
    let mut h = opened(&["copter.bin"]);
    for q in ["cursor 2.5 s", "goto 3.2 m", "measure +500 ms", "measure 1.5 min"] {
        let (front, ranked) = h.state_mut().completions(q);
        let labels: Vec<&str> = front.iter().chain(&ranked).map(|e| e.label.as_str()).collect();
        assert!(labels.is_empty(), "{q}: {labels:?}");
    }
    // An expression on its own still gets them, as does MAVExplorer's condition.
    assert!(!h.state_mut().completions("ATT.R").0.is_empty());
    let (front, _) = h.state_mut().completions("condition GPS.Status >= 3 and ATT.Ro");
    let labels: Vec<&str> = front.iter().map(|e| e.label.as_str()).collect();
    assert!(labels.iter().any(|l| l.ends_with("ATT.Roll")), "{labels:?}");
    assert!(h.state_mut().completions("condition clear").0.is_empty());
}

/// `add` takes what `graph` does and adds it to the active plot; alone, or naming one of
/// the palette's own actions, it stays a search.
#[test]
fn add_puts_series_on_the_active_plot() {
    let mut h = opened(&["copter.bin"]);
    let ctx = h.ctx.clone();
    graph(&mut h, "ATT.Roll");
    let n = plots(h.state()).len();
    let active = |h: &Harness<'_, App>| {
        let id = h.state().st.shared.active_plot.unwrap();
        plots(h.state()).into_iter().find(|p| p.id == id).unwrap().graph_spec()
    };
    for (typed, want) in [
        ("add ATT.DesRoll", "ATT.Roll ATT.DesRoll"),
        ("ADD ATT.Pitch-ATT.DesPitch BARO.Alt:2", "ATT.Roll ATT.DesRoll ATT.Pitch-ATT.DesPitch BARO.Alt:2"),
    ] {
        let e = h.state_mut().typed(typed).unwrap();
        assert!(e.enabled && e.label.ends_with("to the active plot"), "{}", e.label);
        h.state_mut().run(&ctx, e.cmd);
        frames(&mut h, 2);
        assert_eq!(active(&h), want);
    }
    assert_eq!(plots(h.state()).len(), n, "no new plot");

    // Unfinished or wrong names can't run; fields complete, and presets add to this plot.
    assert!(!h.state_mut().typed("add ATT.Nope").unwrap().enabled);
    assert!(!h.state_mut().typed("add roll").unwrap().enabled);
    let (front, _) = h.state_mut().completions("add ATT.Ro");
    assert!(front.iter().any(|e| matches!(&e.cmd, palette::Cmd::Complete(t) if t == "add ATT.Roll")));
    let (front, _) = h.state_mut().completions("add attitude");
    assert!(front.iter().any(|e| matches!(e.cmd, palette::Cmd::AddToActive(_))));
    assert!(!front.iter().any(|e| matches!(e.cmd, palette::Cmd::PresetNewPlot { .. })));

    // From the first letter on, and where only the line listing `add` itself would match.
    for q in ["add a", "add s", "add fi"] {
        assert!(!h.state_mut().completions(q).0.is_empty(), "{q}");
    }

    // Searches, as without the command.
    for q in ["add", "add ", "add series", "add note", "add widget", "add :1"] {
        assert!(h.state_mut().typed(q).is_none(), "{q}");
        assert!(h.state_mut().completions(q).0.is_empty(), "{q}");
    }
    // Enter on "add" alone still starts a new series.
    let before = active(&h);
    h.state_mut().palette.show_with("add");
    frames(&mut h, 2);
    h.key_press(egui::Key::Enter);
    frames(&mut h, 3);
    assert!(!h.state().palette.open);
    assert_eq!(active(&h), before);
    let id = h.state().st.shared.active_plot.unwrap();
    assert!(plots(h.state()).into_iter().find(|p| p.id == id).unwrap().edit.is_some(), "the series editor opens");

    // With no plot active, in a new one.
    h.state_mut().st.shared.active_plot = None;
    let e = h.state_mut().typed("add BARO.Alt").unwrap();
    h.state_mut().run(&ctx, e.cmd);
    frames(&mut h, 2);
    assert_eq!(active(&h), "BARO.Alt");
    assert_eq!(plots(h.state()).len(), n + 1);
}

/// The arrow keys step the cursor through the active plot's samples, with Shift by a
/// second and Alt by ten; Home and End go to the ends; and the keys are left alone while
/// the palette is open.
#[test]
fn keys_step_the_cursor() {
    use egui::{Key, Modifiers};
    let mut h = opened(&["copter.bin"]);
    graph(&mut h, "ATT.Roll");
    let (t0, t1) = h.state().st.time_span().unwrap();
    let (a, b) = (t0 + 20.0, t0 + 40.0);
    h.state_mut().st.shared.zoom(Some((a, b)));
    until(&mut h, "the plot to draw", |a| a.st.shared.view_x.is_some() && a.st.shared.zoom_to.is_none());
    let around = |h: &Harness<'_, App>, t: f64| {
        let id = h.state().st.shared.active_plot.expect("an active plot");
        plots(h.state()).into_iter().find(|p| p.id == id).unwrap().samples_around(t)
    };
    let cursor = |h: &Harness<'_, App>| h.state().st.shared.cursor_t.expect("a cursor");
    let press = |h: &mut Harness<'_, App>, m: Modifiers, k: Key| {
        h.key_press_modifiers(m, k);
        frames(h, 2);
    };
    h.state_mut().st.shared.cursor_t = Some(t0 + 30.0);
    // The field is read on a worker: until then the plot is drawn without it.
    until(&mut h, "the series to be drawn", |a| plots(a).iter().any(|p| p.samples_around(t0 + 30.0).1.is_some()));
    let (_, Some(next)) = around(&h, t0 + 30.0) else { panic!("samples after 30 s") };
    press(&mut h, Modifiers::NONE, Key::ArrowRight);
    assert_eq!(cursor(&h), next, "to the next sample");
    let (Some(prev), _) = around(&h, next) else { panic!() };
    press(&mut h, Modifiers::NONE, Key::ArrowLeft);
    assert_eq!(cursor(&h), prev, "back a sample");
    assert!(prev < next && next - prev < 0.2, "ATT is logged at 10 Hz or more: {prev} {next}");
    press(&mut h, Modifiers::SHIFT, Key::ArrowRight);
    assert!((cursor(&h) - (prev + 1.0)).abs() < 1e-9, "a second on");
    press(&mut h, Modifiers::ALT, Key::ArrowLeft);
    assert!((cursor(&h) - (prev - 9.0)).abs() < 1e-9, "ten seconds back");
    press(&mut h, Modifiers::NONE, Key::End);
    assert_eq!(cursor(&h), t1);
    let (x0, x1) = h.state().st.shared.view_x.unwrap();
    assert!(x0 <= t1 && t1 <= x1, "the plots moved to it: {x0}..{x1}");
    press(&mut h, Modifiers::NONE, Key::Home);
    assert_eq!(cursor(&h), t0);
    // The palette takes the arrows itself.
    h.state_mut().palette.open = true;
    frames(&mut h, 2);
    press(&mut h, Modifiers::NONE, Key::ArrowRight);
    assert_eq!(cursor(&h), t0, "not moved while the palette is open");
}

/// A video export reads the overlay's values from the log it was started on, though
/// another log is shown by the time they have been read.
#[test]
fn a_video_export_keeps_its_log() {
    let mut h = opened(&["copter.bin", "plane.bin"]);
    let ctx = h.ctx.clone();
    let st = &mut h.state_mut().st;
    let (copter, plane) = (st.logs[0].id, st.logs[1].log.clone());
    st.current = 1;
    let src = crate::video::overlay::Source::for_log(st, &ctx, copter, None).expect("the log is open");
    assert!(std::sync::Arc::ptr_eq(&src.log, &st.logs[0].log), "copter.bin's values");
    let shown = crate::video::overlay::Source::of(st, &ctx).expect("a log is shown");
    assert!(std::sync::Arc::ptr_eq(&shown.log, &plane), "the log shown is plane.bin");
}

/// / opens the palette, with an empty box; in a text box it is a character like any other,
/// also just after a suggestion is picked in an expression.
#[test]
fn slash_opens_the_palette_unless_typing() {
    use egui::accesskit::Role;
    let mut h = opened(&["copter.bin"]);
    let slash = |h: &mut Harness<'_, App>| {
        // As a keyboard sends it: the key, and the character.
        h.key_press(egui::Key::Slash);
        h.event(egui::Event::Text("/".into()));
        frames(h, 3);
    };
    let palette = |h: &Harness<'_, App>| h.state().palette.open;
    slash(&mut h);
    assert!(palette(&h), "opens");
    assert_eq!(h.state().palette.query, "", "and the / is not typed into it");
    slash(&mut h);
    assert!(palette(&h), "stays open");
    assert_eq!(h.state().palette.query, "/", "where / is typed");
    h.key_press(egui::Key::Escape);
    frames(&mut h, 3);
    assert!(!palette(&h));

    // Every text box in the window: the panes' filters, …
    let boxes = h.get_all_by_role(Role::TextInput).count();
    assert!(boxes >= 2, "the Fields and Events filters at least: {boxes}");
    for i in 0..boxes {
        h.get_all_by_role(Role::TextInput).nth(i).expect("a text box").click();
        frames(&mut h, 2);
        slash(&mut h);
        assert!(!palette(&h), "text box {i} keeps its /");
        let v = h.get_all_by_role(Role::TextInput).nth(i).and_then(|n| n.value()).unwrap_or_default();
        assert_eq!(v, "/", "text box {i}");
        h.key_press(egui::Key::Backspace);
        frames(&mut h, 2);
    }

    // … and an expression: typed into as it opens, and after picking a suggestion.
    let expr = |h: &Harness<'_, App>| {
        plots(h.state()).iter().find_map(|p| p.edit.as_ref()).map(|e| e.text.clone()).unwrap_or_default()
    };
    click(&mut h, "+ Add series");
    h.event(egui::Event::Text("GPS.St".into()));
    frames(&mut h, 3);
    h.get_by(|n| n.label().is_some_and(|l| l.starts_with("Status "))).click();
    frames(&mut h, 1);
    slash(&mut h);
    assert!(!palette(&h), "not while an expression is typed");
    assert_eq!(expr(&h), "GPS.Status/");

    // Nor under a dialog.
    h.key_press(egui::Key::Escape);
    frames(&mut h, 3);
    h.state_mut().prefs.open = true;
    frames(&mut h, 3);
    slash(&mut h);
    assert!(!palette(&h), "not under Preferences");
}

/// Space and N are the app's (playback, a note) only while no dialog, menu or focused
/// control takes them; clicking ▶ leaves Space to pause.
#[test]
fn bare_keys_wait_for_dialogs() {
    let mut h = opened(&["copter.bin"]);
    {
        let st = &mut h.state_mut().st;
        st.shared.cursor_t = Some(st.to_timeline(st.logs[0].log.t_min + 30.0));
    }
    let notes = |h: &Harness<'_, App>| {
        let st = &h.state().st;
        st.notes.shown(st.logs[0].id).len()
    };
    h.state_mut().prefs.open = true;
    frames(&mut h, 3);
    for k in [egui::Key::Space, egui::Key::N] {
        h.key_press(k);
        frames(&mut h, 2);
    }
    assert!(!h.state().st.playback.playing, "Space under Preferences doesn't play");
    assert_eq!(notes(&h), 0, "N under Preferences adds no note");
    h.state_mut().prefs.open = false;
    frames(&mut h, 3);
    h.key_press(egui::Key::Space);
    frames(&mut h, 2);
    assert!(h.state().st.playback.playing, "Space plays");
    h.key_press(egui::Key::Space);
    frames(&mut h, 2);
    assert!(!h.state().st.playback.playing, "and pauses");
    click(&mut h, "Play from the cursor (Space)");
    assert!(h.state().st.playback.playing);
    h.key_press(egui::Key::Space);
    frames(&mut h, 2);
    assert!(!h.state().st.playback.playing, "Space after clicking ▶ pauses");
    // Backward: ◀, and Shift+Space, play toward the start; Space pauses either way.
    let t = h.state().st.shared.cursor_t.unwrap();
    click(&mut h, "Play backward from the cursor (Shift+Space)");
    frames(&mut h, 3);
    let pb = &h.state().st.playback;
    assert!(pb.playing && pb.reverse, "◀ plays backward");
    assert!(h.state().st.shared.cursor_t.unwrap() < t, "toward the start");
    h.key_press(egui::Key::Space);
    frames(&mut h, 2);
    assert!(!h.state().st.playback.playing, "Space pauses backward playback");
    h.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::Space);
    frames(&mut h, 2);
    let pb = &h.state().st.playback;
    assert!(pb.playing && pb.reverse, "Shift+Space plays backward");
    click(&mut h, "Play forward from the cursor");
    assert!(h.state().st.playback.playing && !h.state().st.playback.reverse, "▶ turns it forward");
    // Shift+Space as ◀: playing forward, it turns backward; playing backward, it pauses.
    h.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::Space);
    frames(&mut h, 2);
    let pb = &h.state().st.playback;
    assert!(pb.playing && pb.reverse, "Shift+Space turns it backward");
    h.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::Space);
    frames(&mut h, 2);
    assert!(!h.state().st.playback.playing, "Shift+Space pauses backward playback");
    h.key_press_modifiers(egui::Modifiers::CTRL, egui::Key::Space);
    frames(&mut h, 2);
    assert!(!h.state().st.playback.playing, "Ctrl+Space isn't the app's");
    h.key_press(egui::Key::N);
    frames(&mut h, 2);
    assert_eq!(notes(&h), 1, "N adds a note");
    // The palette open, its text box no longer focused (a click on its key line or
    // scrollbar): still not the app's.
    h.state_mut().palette.show();
    frames(&mut h, 2);
    h.ctx.memory_mut(|m| {
        if let Some(id) = m.focused() {
            m.surrender_focus(id);
        }
    });
    frames(&mut h, 2);
    h.key_press(egui::Key::Space);
    frames(&mut h, 2);
    assert!(!h.state().st.playback.playing, "Space under the palette doesn't play");
}

/// Two live links: the plots follow the one shown, and not while a recorded log is. A link
/// nothing came over leaves no recording, and nothing to reopen.
#[test]
fn live_logs_follow_the_one_shown() {
    let mut h = opened(&["copter.bin"]);
    let port = || std::net::UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let connect = |h: &mut Harness<'_, App>| {
        let addr = port();
        h.state_mut().st.connect(crate::live::Source::Udp(addr.to_string()));
        let rec = h.state().st.current_log().unwrap().live.as_ref().expect("connected").recording.clone();
        until(h, "the link to listen", |_| rec.exists());
        (addr, rec)
    };
    // Closed with nothing received.
    let (_, rec) = connect(&mut h);
    h.state_mut().close_current_log();
    assert!(h.state().closed_logs.is_empty(), "nothing to reopen");
    until(&mut h, "its empty recording to go", |_| !rec.exists());
    // Two vehicles, the second's clock far ahead of the first's.
    let out = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let dialect = tlog::Dialect::bundled();
    for boot_ms in [10_000u32, 5_000_000] {
        let (addr, _) = connect(&mut h);
        let mut hb = 5u32.to_le_bytes().to_vec();
        hb.extend([2, 3, 0, 4, 3]);
        let mut att = boot_ms.to_le_bytes().to_vec();
        att.extend([0; 24]);
        for (seq, (id, p)) in [(0, hb), (30, att)].into_iter().enumerate() {
            out.send_to(&tlog::encode(dialect, id, 1, 1, seq as u8, &p).unwrap(), addr).unwrap();
        }
        until(&mut h, "its data", |a| a.st.live_newest().is_some());
    }
    let newest = |h: &mut Harness<'_, App>, i: usize| {
        h.state_mut().st.current = i;
        h.state().st.live_newest()
    };
    h.state_mut().st.logs[2].set_offset(1000.0);
    let (a, b) = (newest(&mut h, 1).unwrap(), newest(&mut h, 2).unwrap());
    assert!(b - a > 900.0, "each its own: {a} {b}");
    assert!(h.state().st.following_live());
    // The recorded log shown: the plots stay where they are put.
    assert_eq!(newest(&mut h, 0), None);
    assert!(!h.state().st.following_live());
    h.state_mut().st.shared.zoom(Some((100.0, 110.0)));
    frames(&mut h, 5);
    let v = h.state().st.shared.view_x.unwrap();
    assert!((v.0 - 100.0).abs() < 1.0, "{v:?}");
}

/// Following a live log whose data has stopped coming: once the panes have caught up, the
/// window isn't drawn again every frame (it waits for new data, or a delayed redraw).
#[test]
fn a_quiet_live_link_stops_redrawing() {
    let mut h = app(Vec::new());
    let addr = std::net::UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    h.state_mut().st.connect(crate::live::Source::Udp(addr.to_string()));
    let rec = h.state().st.current_log().unwrap().live.as_ref().expect("connected").recording.clone();
    until(&mut h, "the link to listen", |_| rec.exists());
    let out = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let dialect = tlog::Dialect::bundled();
    for (seq, boot_ms) in (0..20u32).map(|i| 10_000 + 100 * i).enumerate() {
        let mut att = boot_ms.to_le_bytes().to_vec();
        att.extend([0; 24]);
        out.send_to(&tlog::encode(dialect, 30, 1, 1, seq as u8, &att).unwrap(), addr).unwrap();
    }
    until(&mut h, "its data", |a| a.st.live_newest().is_some());
    assert!(h.state().st.following_live());
    // The clock runs on wall time: a few seconds catch it up with the last sample.
    let start = Instant::now();
    let mut idle = 0;
    while idle < 5 {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "still asking for a frame every frame: {:?}",
            h.ctx.repaint_causes()
        );
        h.step();
        idle = if h.ctx.requested_repaint_last_pass() { 0 } else { idle + 1 };
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// MAGFit's COMPASS_ORIENT override is for the log it was chosen on: another log, and this
/// one when shown again, start from the logged orientation.
#[test]
fn magfit_orientation_override_stays_with_its_log() {
    let mut h = opened(&["copter.bin", "copter-pid.bin"]);
    h.state_mut().st.current = 0;
    click(&mut h, "Tools");
    menu_item(&mut h, "MAGFit");
    // copter.bin's logged orientation fits best.
    shows(&mut h, "Best match (");
    // Pick another from the COMPASS_ORIENT list: the logged one is then the best match.
    h.get_by(|n| n.role() == egui::accesskit::Role::ComboBox && n.value().is_some_and(|v| v.contains(" mG"))).click();
    frames(&mut h, 2);
    let other = texts(&h).into_iter().filter(|t| t.contains(" mG")).nth(1).expect("a second orientation");
    h.get_by_label(&other).click();
    frames(&mut h, 2);
    shows(&mut h, "Best match: ");

    h.state_mut().st.current = 1;
    frames(&mut h, 5);
    h.state_mut().st.current = 0;
    frames(&mut h, 3);
    shows(&mut h, "Best match (");
}

/// Analytic Tune tries a controller notch the log doesn't have, and Reset to log takes it off.
#[test]
fn analytic_tune_adds_a_controller_notch() {
    let mut h = opened(&["copter-pid.bin"]);
    click(&mut h, "Tools");
    menu_item(&mut h, "Analytic Tune");
    shows(&mut h, "PM: ");
    assert!(h.query_by_label("edited").is_none());
    click(&mut h, "NEF");
    shows(&mut h, "edited");
    click(&mut h, "Reset to log");
    frames(&mut h, 3);
    assert!(h.query_by_label("edited").is_none());
}

/// Analytic Tune reads a fixed-wing log's SIDP, says how airspeed scaled the gains, and has no
/// yaw to show. The controller choice is only for logs with both.
#[test]
fn analytic_tune_reads_a_fixed_wing_chirp() {
    let mut h = opened(&["plane-sysid.bin"]);
    click(&mut h, "Tools");
    menu_item(&mut h, "Analytic Tune");
    shows(&mut h, "speed scaler 0.");
    // The toolbar is drawn before the result is taken in, so it names Auto's length a frame later.
    frames(&mut h, 1);
    // 1024 samples are 20 s of Plane's 50 Hz, and the chirp 24 s: Auto takes a shorter segment.
    assert!(h.query_by_label_contains("segments fit").is_none());
    all_named(&h, "a fixed-wing chirp");
    h.get_by(|n| n.role() == egui::accesskit::Role::ComboBox && n.value().is_some_and(|v| v == "Auto (256)")).click();
    frames(&mut h, 2);
    click(&mut h, "1024");
    shows(&mut h, "Only one segment fits");
    assert!(h.query_by_label("TCONST").is_some() && h.query_by_label("ANG P").is_none());
    assert!(h.query_by_label("VTOL").is_none());
    click(&mut h, "Yaw");
    shows(&mut h, "SIDP has no rudder");
}

/// PID review offers All axes in the Step view alone, and Link time for its terms over time
/// alone, in the toolbar as in the other tools.
#[test]
fn pid_review_shows_what_its_view_uses() {
    let mut h = opened(&["copter-pid.bin"]);
    click(&mut h, "Tools");
    menu_item(&mut h, "PID review");
    shows(&mut h, "Source: ");
    let has = |h: &Harness<'_, App>, l: &str| h.query_by_label(l).is_some();
    assert!(has(&h, "All axes") && !has(&h, "Link time"), "Step");
    click(&mut h, "All axes");
    click(&mut h, "Frequency");
    assert!(!has(&h, "All axes") && !has(&h, "Link time"), "Frequency");
    click(&mut h, "PID terms");
    shows(&mut h, "RMS");
    assert!(!has(&h, "All axes") && has(&h, "Link time"), "PID terms over time");
    click(&mut h, "Noise FFT");
    assert!(!has(&h, "Link time"), "PID terms as FFT");
}

/// Plot range only, on from the start, follows the plots; and a result still shown while the
/// next is worked out says what it was computed over, not what the next will be.
#[test]
fn analytic_tune_follows_the_plots_range() {
    let pill = |h: &Harness<'_, App>| texts(h).into_iter().find(|t| t.starts_with("Range: ")).unwrap_or_default();
    let mut h = opened(&["copter-pid.bin"]);
    click(&mut h, "Tools");
    menu_item(&mut h, "Analytic Tune");
    shows(&mut h, "Range: whole log");
    h.get_by_label("Plot range only").click();
    h.step();
    h.step();
    assert!(pill(&h).starts_with("Range: whole log"), "still the old result: {}", pill(&h));
    shows(&mut h, "Range: plot view");
    h.get_by_label("Armed only").click();
    h.step();
    h.step();
    assert!(pill(&h).ends_with("armed only"), "still the old result: {}", pill(&h));
    let t0 = Instant::now();
    while pill(&h).ends_with("armed only") {
        assert!(t0.elapsed() < Duration::from_secs(60), "{}", pill(&h));
        h.step();
        std::thread::sleep(Duration::from_millis(10));
    }
    // Ticked before the pane's first result, then zoomed.
    let prefs = h.state().st.analytic_tune.prefs();
    assert!(prefs.plot_range_only);
    let mut h = opened(&["copter-pid.bin"]);
    h.state_mut().st.analytic_tune.set_prefs(&prefs);
    click(&mut h, "Tools");
    menu_item(&mut h, "Analytic Tune");
    shows(&mut h, "Range: plot view");
    let before = pill(&h);
    h.state_mut().goto_range(55.0, 75.0);
    let t0 = Instant::now();
    while pill(&h) == before || !pill(&h).contains("(20.0 s)") {
        assert!(t0.elapsed() < Duration::from_secs(60), "{}", pill(&h));
        h.step();
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// MAGFit's plot and the log plots share one time range: zooming its plot zooms them, its
/// analysis follows with Plot range only and then rests, and the palette's switch parts them.
#[test]
fn magfits_time_is_the_plots_time() {
    let mut h = opened(&["copter.bin"]);
    click(&mut h, "Tools");
    menu_item(&mut h, "MAGFit");
    shows(&mut h, "Range: whole log");
    shows(&mut h, "Best match (");
    h.get_by_label("Link time");
    h.get_by_label("Plot range only").click();
    shows(&mut h, "Range: plot view");
    let view = |h: &Harness<'_, App>| h.state().st.shared.view_x.unwrap();
    let wheel = |h: &mut Harness<'_, App>, points: f32| {
        // Over the pane's plot, at the bottom of the window.
        h.hover_at(egui::pos2(600.0, 930.0));
        h.step();
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, points),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        });
        frames(h, 10);
    };
    let pill = |h: &Harness<'_, App>| texts(h).into_iter().find(|t| t.starts_with("Range: ")).unwrap_or_default();
    let (full, whole) = (view(&h), pill(&h));
    wheel(&mut h, 150.0);
    let zoomed = view(&h);
    assert!(zoomed.1 - zoomed.0 < 0.8 * (full.1 - full.0), "{full:?} to {zoomed:?}");
    let t0 = Instant::now();
    while pill(&h) == whole {
        assert!(t0.elapsed() < Duration::from_secs(60), "{}", pill(&h));
        h.step();
        std::thread::sleep(Duration::from_millis(10));
    }
    // At rest: neither the range nor the result changes any more.
    let result = pill(&h);
    for _ in 0..50 {
        h.step();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!((view(&h), pill(&h)), (zoomed, result));

    let ctx = h.ctx.clone();
    h.state_mut().run(&ctx, palette::Cmd::LinkToolTime);
    frames(&mut h, 2);
    wheel(&mut h, 150.0);
    assert_eq!(view(&h), zoomed, "unlinked");
}

/// The Tools menu opens an analysis tool in the Tuning workspace, and Window → Panes shows
/// the grouped section headers.
#[test]
fn tools_menu_opens_tuning_workspace_and_panes_menu_is_grouped() {
    let mut h = opened(&["copter.bin"]);
    click(&mut h, "Tools");
    menu_item(&mut h, "Analytic Tune");
    frames(&mut h, 3);
    assert!(panes(h.state()).contains(&Pane::AnalyticTune), "Analytic Tune opened");
    assert_eq!(h.state().workspace, Some(Workspace::Tuning));

    // The command palette opens the same tools by name.
    let cmd = h.state_mut().commands().into_iter().find(|e| e.label == "Airspeed Fit").expect("the command");
    assert!(cmd.enabled);
    let ctx = h.ctx.clone();
    h.state_mut().run(&ctx, cmd.cmd);
    frames(&mut h, 3);
    assert!(panes(h.state()).contains(&Pane::AirspeedFit), "Airspeed Fit opened");
    assert!(panes(h.state()).contains(&Pane::AnalyticTune), "Analytic Tune stays open");

    // MAGFit, from inside the workspace, brings the Map beside it as the workspace does.
    assert!(!panes(h.state()).contains(&Pane::Map));
    click(&mut h, "Tools");
    menu_item(&mut h, "MAGFit");
    frames(&mut h, 3);
    assert!(panes(h.state()).contains(&Pane::MagFit) && panes(h.state()).contains(&Pane::Map));

    click(&mut h, "Window");
    menu_item(&mut h, "Panes");
    let labels = texts(&h);
    for header in ["Views", "Log data", "Analysis"] {
        assert!(labels.iter().any(|t| t == header), "missing group header {header:?} in {labels:?}");
    }
}

/// The Sound menu's speaker mutes and unmutes the video's sound.
#[test]
fn the_speaker_mutes_the_video() {
    let dir = std::env::temp_dir().join(format!("strake-gui-speaker-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let Some(video) = crate::video::test_video_with_sound(&dir) else {
        eprintln!("ffmpeg not found: the Sound menu not tested");
        return;
    };
    let mut h = opened(&["copter.bin"]);
    {
        let ctx = h.ctx.clone();
        crate::video::open(&ctx, &mut h.state_mut().st, &video);
    }
    let audio = |a: &App| a.st.video.player.as_ref().and_then(|p| p.info()).is_some_and(|i| i.audio);
    until(&mut h, "the video to be read", audio);
    assert!(h.state().st.settings.video_sound.on);
    click(&mut h, "Sound    ");
    click(&mut h, "🔊");
    assert!(!h.state().st.settings.video_sound.on, "muted");
    click(&mut h, "🔇");
    assert!(h.state().st.settings.video_sound.on, "playing again");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Each tab bar's "+" adds its plot to that group, in front, whether or not it held plots.
#[test]
fn the_tab_bars_plus_adds_a_plot_to_its_group() {
    let mut h = opened(&["copter.bin"]);
    let label = h.state().dock.translations.accessibility.add_button.clone();
    let at: Vec<egui::Pos2> = h.get_all_by_label(&label).map(|n| n.rect().center()).collect();
    assert!(at.len() >= 3, "plots, views and Fields at least: {at:?}");
    for pos in at {
        let before = plots(h.state()).len();
        let button = h.get_all_by_label(&label).find(|n| n.rect().contains(pos)).expect("still there");
        button.click();
        frames(&mut h, 3);
        assert_eq!(plots(h.state()).len(), before + 1);
        let id = h.state().st.shared.active_plot.expect("the new plot");
        let group = h.state().dock.iter_leaves().map(|(_, l)| l).find(|l| l.rect.contains(pos)).expect("a group");
        let front = &group.tabs[group.active.0];
        assert!(matches!(front, Tab::Plot(p) if p.id == id), "the new plot is in front where + was clicked");
    }
}

/// M puts the A/B ruler at the cursor, as Shift+click does under the pointer: A, then B,
/// then A again; and waits while the palette is open.
#[test]
fn m_marks_the_ruler_at_the_cursor() {
    let mut h = opened(&["copter.bin"]);
    let t0 = h.state().st.shared.cursor_t.unwrap_or_default();
    h.state_mut().st.shared.cursor_t = Some(t0);
    frames(&mut h, 2);
    let ruler = |h: &Harness<'_, App>| h.state().st.shared.ruler;
    h.key_press(egui::Key::M);
    frames(&mut h, 2);
    assert_eq!(ruler(&h), Some((t0, None)), "A at the cursor");
    h.state_mut().st.shared.cursor_t = Some(t0 + 2.0);
    h.key_press(egui::Key::M);
    frames(&mut h, 2);
    assert_eq!(ruler(&h), Some((t0, Some(t0 + 2.0))), "B at the cursor");
    h.state_mut().palette.open = true;
    frames(&mut h, 2);
    h.key_press(egui::Key::M);
    frames(&mut h, 2);
    assert_eq!(ruler(&h), Some((t0, Some(t0 + 2.0))), "not while the palette is open");
}

/// Shift+M puts the next ruler mark, and the cursor, at the peak or trough nearest the
/// cursor (in the active plot, with the mouse elsewhere); pressed again, at the next one.
/// M alone doesn't fire with it.
#[test]
fn shift_m_marks_the_nearest_peak() {
    use egui::{Key, Modifiers};
    let mut h = opened(&["copter.bin"]);
    graph(&mut h, "ATT.Roll");
    let (t0, _) = h.state().st.time_span().unwrap();
    let (a, b) = (t0 + 20.0, t0 + 40.0);
    h.state_mut().st.shared.zoom(Some((a, b)));
    until(&mut h, "the plot to draw", |a| a.st.shared.view_x.is_some() && a.st.shared.zoom_to.is_none());
    let mid = (a + b) / 2.0;
    h.state_mut().st.shared.cursor_t = Some(mid);
    frames(&mut h, 2);
    h.key_press_modifiers(Modifiers::SHIFT, Key::M);
    frames(&mut h, 3);
    let st = &h.state().st;
    let Some((pa, None)) = st.shared.ruler else { panic!("A alone: {:?}", st.shared.ruler) };
    assert!(pa != mid && (a..=b).contains(&pa), "a turn in view, not the cursor: {pa}");
    assert_eq!(st.shared.cursor_t, Some(pa), "the cursor moves to it");
    h.key_press_modifiers(Modifiers::SHIFT, Key::M);
    frames(&mut h, 3);
    let st = &h.state().st;
    let Some((a2, Some(pb))) = st.shared.ruler else { panic!("A and B: {:?}", st.shared.ruler) };
    assert_eq!(a2, pa);
    assert!(pb != pa && (a..=b).contains(&pb), "the next turn: {pb}");
    // With the pointer on the plot, the turn nearest the pointer's time, not the cursor's.
    h.state_mut().st.shared.ruler = None;
    h.state_mut().st.shared.cursor_t = Some(mid);
    let p = a + 3.0;
    let id = h.state().st.shared.active_plot.expect("an active plot");
    let tr = plots(h.state()).into_iter().find(|t| t.id == id).and_then(|t| t.transform).expect("drawn");
    let pos = egui::pos2(tr.position_from_point_x(p), tr.frame().center().y);
    h.event(egui::Event::PointerMoved(pos));
    frames(&mut h, 3);
    h.key_press_modifiers(Modifiers::SHIFT, Key::M);
    frames(&mut h, 3);
    let Some((pp, None)) = h.state().st.shared.ruler else { panic!("A: {:?}", h.state().st.shared.ruler) };
    assert!((pp - p).abs() < (mid - p).abs() / 2.0, "near the pointer ({p}), not the cursor ({mid}): {pp}");
}

/// Fields added from the Fields pane are grouped onto axes by unit, though their values are
/// still being read from the log when they are added.
#[test]
fn fields_read_after_they_are_added_get_their_own_axes() {
    let mut h = opened(&["copter.bin"]);
    let ctx = h.ctx.clone();
    let st = &mut h.state_mut().st;
    let log = st.current_id().expect("a log");
    assert!(!st.log(log).unwrap().ready("BARO.Temp", &ctx), "not read yet, or this tests nothing");
    for f in ["BARO.Press", "BARO.Temp"] {
        let spec = st.spec(log, f, false);
        st.add_requests.push(spec);
    }
    let axes = |a: &App| -> Vec<usize> {
        let p = plots(a).into_iter().find(|p| !p.series.is_empty());
        p.map_or(vec![], |p| p.series.iter().filter(|s| !s.axis_pending).map(|s| s.axis).collect())
    };
    until(&mut h, "the fields to be read", |a| axes(a).len() == 2);
    assert_eq!(axes(h.state()), [0, 1], "pressure and temperature each have their own");
}

/// Fields plotted from the palette are grouped onto axes as clicked ones are, unless the
/// text says which go on the right.
#[test]
fn the_palette_groups_fields_onto_axes() {
    let mut h = opened(&["copter.bin"]);
    let ctx = h.ctx.clone();
    let mut axes = |cmds: Vec<palette::Cmd>| -> Vec<usize> {
        for c in cmds {
            h.state_mut().run(&ctx, c);
            frames(&mut h, 2);
        }
        let id = h.state().st.shared.active_plot;
        let series =
            |a: &App| plots(a).into_iter().find(|p| Some(p.id) == id).map(|p| p.series.clone()).unwrap_or_default();
        until(&mut h, "the axes to be chosen", |a| series(a).iter().all(|s| !s.axis_pending));
        series(h.state()).iter().map(|s| s.axis).collect()
    };
    let graph = |s: &str| palette::Cmd::Graph(s.into());
    let add = |s: &str| palette::Cmd::AddToActive(s.into());
    assert_eq!(axes(vec![graph("GPS.Lat GPS.Lng")]), [0, 1]);
    assert_eq!(axes(vec![graph("GPS.Lat"), add("GPS.Lng")]), [0, 1]);
    assert_eq!(axes(vec![graph("BARO.Press BARO.Temp ATT.Roll:2")]), [0, 0, 1], "as written");
}

/// A field added below a graph spec's series still being read (which keeps the axis the spec
/// gave it) waits for it, and is grouped with it.
#[test]
fn a_field_added_below_one_being_read_waits_for_it() {
    let mut h = opened(&["copter.bin"]);
    let ctx = h.ctx.clone();
    let id = plots(h.state()).first().expect("a plot").id;
    let app = h.state_mut();
    let log = app.st.current_id().expect("a log");
    let mut tab = std::mem::replace(app.plot_mut(id).unwrap(), PlotTab::new(id, ""));
    // Read already, so nothing but the series above holds it back.
    assert!(app.st.log(log).unwrap().ready("GPS.Lng", &ctx));
    assert!(crate::plot::add_spec(&mut app.st, &mut tab, "BARO.Press").is_none());
    let spec = app.st.spec(log, "GPS.Lng", false);
    crate::plot::push_series(&mut app.st, &mut tab, spec);
    assert!(tab.series[1].axis_pending, "waits for BARO.Press");
    *app.plot_mut(id).unwrap() = tab;
    let series = |a: &App| plots(a).into_iter().find(|p| p.id == id).map(|p| p.series.clone()).unwrap_or_default();
    until(&mut h, "the axis to be chosen", |a| series(a).iter().all(|s| !s.axis_pending));
    assert_eq!(series(h.state()).iter().map(|s| s.axis).collect::<Vec<_>>(), [0, 1]);
}

/// The Filter menu's condition completes field names as the legend does. A suggestion
/// clicked goes in without closing the menu; Enter sets the condition; Esc leaves it.
#[test]
fn the_filter_condition_completes_field_names() {
    use egui::accesskit::Role;
    let mut h = opened(&["copter.bin"]);
    // `act` on the condition box in the menu opened last.
    let on_box = |h: &mut Harness<'_, App>, act: &dyn Fn(&egui_kittest::Node<'_>)| {
        {
            let menus: Vec<_> = h.get_all_by_role(Role::Menu).collect();
            let menu = menus.last().expect("the Filter menu open");
            act(&menu.query_by(|n| n.role() == Role::TextInput).expect("the condition box"));
        }
        frames(h, 2);
    };
    click(&mut h, "Filter");
    on_box(&mut h, &|n| n.click());
    on_box(&mut h, &|n| n.type_text("GPS.St"));
    // Pointed at, then clicked, as by hand.
    h.get_by(|n| n.label().is_some_and(|l| l.starts_with("Status "))).hover();
    frames(&mut h, 2);
    h.get_by(|n| n.label().is_some_and(|l| l.starts_with("Status "))).click();
    frames(&mut h, 3);
    assert_eq!(h.state().st.shared.condition_draft.0.text, "GPS.Status");
    assert!(h.get_all_by_role(Role::Menu).next().is_some(), "the menu stays open");
    on_box(&mut h, &|n| n.type_text(" >= 3"));
    h.key_press(egui::Key::Enter);
    frames(&mut h, 3);
    assert_eq!(h.state().st.shared.filter.condition, "GPS.Status >= 3");
    // Typed on (suggestions open), then Esc: the menu closes, and the condition in use stays.
    on_box(&mut h, &|n| n.type_text(" && ATT.R"));
    let menus = |h: &Harness<'_, App>| h.get_all_by_role(Role::Menu).count();
    let open = menus(&h);
    h.key_press(egui::Key::Escape);
    frames(&mut h, 2);
    assert_eq!(menus(&h), open - 1, "Esc closes the Filter menu (the menu bar stays)");
    assert_eq!(h.state().st.shared.filter.condition, "GPS.Status >= 3");
    // Apply pressed and released in separate frames, as by hand, with the suggestions open:
    // the box loses focus on the release, but Apply doesn't move out from under the pointer.
    h.get_by(|n| n.label().is_some_and(|l| l.starts_with("Filter: "))).click();
    frames(&mut h, 2);
    on_box(&mut h, &|n| n.click());
    h.key_press(egui::Key::End);
    frames(&mut h, 2);
    on_box(&mut h, &|n| n.type_text("o"));
    assert!(
        h.query_by(|n| n.label().is_some_and(|l| l.starts_with("Roll "))).is_some(),
        "suggestions open: {:?}",
        h.state().st.shared.condition_draft.0.text
    );
    let apply = {
        let menus: Vec<_> = h.get_all_by_role(Role::Menu).collect();
        menus
            .last()
            .unwrap()
            .get_by(|n| n.role() == Role::Button && n.label().as_deref() == Some("Apply"))
            .rect()
            .center()
    };
    h.hover_at(apply);
    frames(&mut h, 2);
    h.drag_at(apply);
    frames(&mut h, 2);
    h.drop_at(apply);
    frames(&mut h, 2);
    assert_eq!(h.state().st.shared.filter.condition, "GPS.Status >= 3 && ATT.Ro");
}

/// Show thrust curve, from the command palette: Info shows its Thrust curve part, unfolded
/// even when it was folded; on a log without multicopter motors it says why it can't.
#[test]
fn the_palette_shows_the_thrust_curve() {
    let mut h = opened(&["copter.bin"]);
    h.state_mut().st.show_pane = Some("Info");
    frames(&mut h, 4);
    let shown = |h: &Harness<'_, App>| texts(h).iter().any(|t| t.starts_with("MOT_THST_EXPO="));
    assert!(shown(&h), "open from the start");
    // Tall enough to show the part's header, to fold it.
    h.set_size(egui::vec2(1600.0, 4000.0));
    frames(&mut h, 2);
    click(&mut h, "Thrust curve");
    frames(&mut h, 30); // (it folds over a few frames)
    h.set_size(egui::vec2(1600.0, 1000.0));
    assert!(!shown(&h), "folded");
    let cmd = h.state_mut().commands().into_iter().find(|e| e.label == "Show thrust curve").expect("the command");
    assert!(cmd.enabled);
    let ctx = h.ctx.clone();
    h.state_mut().run(&ctx, cmd.cmd);
    frames(&mut h, 30);
    assert!(shown(&h), "unfolded");
    assert!(h.state().st.info_reveal.is_none(), "taken");

    let mut h = opened(&["plane.bin"]);
    let cmd = h.state_mut().commands().into_iter().find(|e| e.label == "Show thrust curve").expect("the command");
    assert!(!cmd.enabled && cmd.why.as_deref().is_some_and(|w| w.contains("MOT_SPIN_MIN")));
}

/// A tool opened from the Tools menu fills an empty active plot with its sources, and leaves
/// a plot with series alone; its Plot sources button (and the palette) then plots them in a
/// new plot. Every tool names only fields the log has.
/// Each Spectrum view shows only the controls it uses, and the notches that are off share
/// a row with their switches alone.
#[test]
fn spectrum_shows_what_its_view_uses() {
    let mut h = opened(&["copter.bin"]);
    click(&mut h, "Tools");
    menu_item(&mut h, "Spectrum / Filter Tool");
    let shows = |h: &Harness<'_, App>, label: &str| h.query_all_by_label(label).next().is_some();
    let wait = |h: &mut Harness<'_, App>, label: &str| {
        let start = Instant::now();
        while h.query_all_by_label(label).next().is_none() {
            assert!(start.elapsed() < Duration::from_secs(60), "waited a minute for {label}");
            h.step();
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    for label in ["Hold range", "Filter sim", "Auto gyro"] {
        assert!(shows(&h, label), "FFT has {label}");
    }
    click(&mut h, "Filter sim");
    wait(&mut h, "Notch 1");
    for n in &mut h.state_mut().st.spectrum.filter.notches {
        n.enabled = false;
    }
    frames(&mut h, 3);
    assert!(shows(&h, "Notch 1") && !shows(&h, "per motor"), "off: only its switch");
    click(&mut h, "Notch 1");
    assert!(h.state().st.spectrum.filter.notches[0].enabled, "switched on in the shared row");
    click(&mut h, "Filter sim");
    assert!(!shows(&h, "Notch 1"));

    // Campbell sorts the spectra by motor speed (this log has the throttle).
    click(&mut h, "Campbell");
    wait(&mut h, "against");
    assert!(shows(&h, "Filter sim") && shows(&h, "Notches") && !shows(&h, "Log frequency"));
    assert!(!shows(&h, "Notch 1"), "the filter panel comes with Filter sim");

    // Bode is the filters' response: always with them, and without the spectrum's options.
    click(&mut h, "Bode");
    wait(&mut h, "Notch 1");
    assert!(shows(&h, "Hold range") && !shows(&h, "Filter sim"));
    click(&mut h, "Rate PID");
    for label in ["Hold range", "Filter sim", "Auto gyro", "Plot sources"] {
        assert!(!shows(&h, label), "Rate PID doesn't use {label}");
    }
    click(&mut h, "FFT");
    assert!(!shows(&h, "Notch 1"), "Bode leaves Filter sim as it was");
}

#[test]
fn tools_plot_their_sources() {
    use crate::tool_sources::Tool;
    let fields_logged = |h: &Harness<'_, App>, tool: Tool| {
        let st = &h.state().st;
        let log = &st.current_log().unwrap().log;
        let src = tool.sources(st).unwrap_or_else(|| panic!("{tool:?} has sources"));
        for (e, _) in expr::split_graph_spec(&src.spec) {
            let (msg, f) = e.split_once('.').unwrap();
            assert!(log.messages.get(msg).is_some_and(|t| t.has_num(f)), "{tool:?}: {e}");
        }
    };
    let h = opened(&["plane.bin"]);
    fields_logged(&h, Tool::AirspeedFit);
    let mut h = opened(&["copter.bin"]);
    assert!(series(h.state()).is_empty(), "the plot starts empty");
    for tool in Tool::ALL.into_iter().filter(|&t| t != Tool::AirspeedFit) {
        fields_logged(&h, tool);
    }
    assert!(Tool::AirspeedFit.sources(&h.state().st).is_none(), "no ARSP in a copter log");

    click(&mut h, "Tools");
    menu_item(&mut h, "PID review");
    assert_eq!(series(h.state()), ["RATE.RDes", "RATE.R", "RATE.ROut"]);
    assert!(plots(h.state()).iter().any(|p| p.title == "PID review: Roll"));

    // The active plot has series now: opening another tool leaves the plots as they are.
    let n = plots(h.state()).len();
    click(&mut h, "Tools");
    menu_item(&mut h, "MAGFit");
    assert_eq!(plots(h.state()).len(), n);
    assert_eq!(series(h.state()).len(), 3);

    // Plot sources, by hand: a new plot.
    click(&mut h, "Plot sources");
    frames(&mut h, 2);
    assert_eq!(plots(h.state()).len(), n + 1);
    assert!(series(h.state()).iter().any(|s| s.ends_with(".MagX")), "{:?}", series(h.state()));

    let cmd = h.state_mut().commands().into_iter().find(|e| e.label == "Plot sources: SysID").expect("the command");
    let ctx = h.ctx.clone();
    h.state_mut().run(&ctx, cmd.cmd);
    frames(&mut h, 2);
    assert_eq!(plots(h.state()).len(), n + 2);
    assert!(errors(h.state()).is_empty(), "{:?}", errors(h.state()));
}

/// With no log open, the plot offers the ways to open one, and a recent log opens from there.
#[test]
fn the_start_screen_opens_a_log() {
    let mut h = app(Vec::new());
    frames(&mut h, 3);
    all_named(&h, "start screen");
    assert!(h.query_by_label("+ Add series").is_none(), "no plot toolbar without a log");
    click(&mut h, "Connect to a vehicle…");
    assert!(h.state().connect.is_some());
    h.state_mut().connect = None;
    click(&mut h, "Find logs in a folder…");
    frames(&mut h, 2);
    assert!(panes(h.state()).contains(&Pane::LogFinder));
    h.state_mut().st.settings.recent = vec![test_log("copter.bin")];
    frames(&mut h, 2);
    click(&mut h, "copter.bin");
    until(&mut h, "the recent log", loaded(1));
    assert_eq!(errors(h.state()), Vec::<String>::new());
}

/// An empty plot offers common graphs of each kind of log, and one click plots one.
#[test]
fn an_empty_plot_offers_common_graphs() {
    for (log, button, expr) in
        [("copter.bin", "Battery", "BAT.Volt"), ("copter.tlog", "Attitude", "degrees(ATTITUDE.roll)")]
    {
        let mut h = opened(&[log]);
        all_named(&h, log);
        click(&mut h, button);
        assert!(series(h.state()).iter().any(|s| s == expr), "{log}: {:?}", series(h.state()));
        assert!(h.query_by_label(button).is_none(), "{log}: the choices go once there is data");
        assert_eq!(errors(h.state()), Vec::<String>::new());
    }
}

/// Scrolling on a value axis scales it alone, dragging shifts it alone, and a double-click
/// fits it again; with Auto Y off the same, and the other axis stays as shown.
#[test]
fn a_value_axis_is_scaled_and_shifted_alone() {
    let mut h = opened(&["copter.bin"]);
    // (a test frame is a quarter of a second)
    h.ctx.options_mut(|o| o.input_options.max_double_click_delay = 0.8);
    graph(&mut h, "ATT.Roll BARO.Alt:2");
    let id = h.state().st.shared.active_plot.expect("an active plot");
    auto_y_on(&mut h, id);
    until(&mut h, "both series", |a| {
        plots(a).iter().any(|p| p.id == id && p.series.len() == 2 && p.series.iter().all(|s| !s.axis_pending))
            && a.st.shared.zoom_to.is_none()
    });
    frames(&mut h, 5);
    fn plot<'a>(h: &'a Harness<'_, App>, id: u64) -> &'a PlotTab {
        plots(h.state()).into_iter().find(|t| t.id == id).unwrap()
    }
    let shown = |h: &Harness<'_, App>| [0, 1].map(|ax| plot(h, id).axis_shown(ax));
    let close = |a: (f64, f64), b: (f64, f64)| {
        let e = (b.1 - b.0) * 1e-6;
        (a.0 - b.0).abs() < e && (a.1 - b.1).abs() < e
    };
    let button = |h: &mut Harness<'_, App>, pos: egui::Pos2, pressed: bool| {
        let (button, modifiers) = (egui::PointerButton::Primary, egui::Modifiers::NONE);
        h.event(egui::Event::PointerButton { pos, button, pressed, modifiers });
        h.step();
    };
    for auto_y in [true, false] {
        if !auto_y {
            let before = shown(&h);
            let ctx = h.ctx.clone();
            h.state_mut().run(&ctx, palette::Cmd::AutoY(false));
            frames(&mut h, 3);
            let now = shown(&h);
            assert!(close(now[0], before[0]) && close(now[1], before[1]), "Auto Y off moves nothing");
        }
        for ax in [0, 1] {
            let what = format!("axis {}, Auto Y {auto_y}", ax + 1);
            let other = 1 - ax;
            let frame = *plot(&h, id).transform.unwrap().frame();
            let x = if ax == 0 { frame.left() - 20.0 } else { frame.right() + 20.0 };
            let pos = egui::pos2(x, frame.center().y);
            let start = shown(&h);
            h.event(egui::Event::PointerMoved(pos));
            frames(&mut h, 2);
            h.event(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, 100.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers: egui::Modifiers::NONE,
            });
            frames(&mut h, 10);
            let zoomed = shown(&h);
            let span = |r: (f64, f64)| r.1 - r.0;
            assert!(span(zoomed[ax]) < span(start[ax]) * 0.9, "{what}: {:?} to {:?}", start[ax], zoomed[ax]);
            assert!(close(zoomed[other], start[other]), "{what}: the other stays");
            assert_eq!(plot(&h, id).auto_y(), auto_y, "{what}");

            button(&mut h, pos, true);
            let to = pos + egui::vec2(0.0, 50.0);
            h.event(egui::Event::PointerMoved(to));
            frames(&mut h, 2);
            button(&mut h, to, false);
            frames(&mut h, 3);
            let moved = shown(&h);
            let by = span(zoomed[ax]) * 50.0 / frame.height() as f64;
            let want = (zoomed[ax].0 + by, zoomed[ax].1 + by);
            assert!(close(moved[ax], want), "{what}: {:?}, not {want:?}", moved[ax]);
            assert!(close(moved[other], start[other]), "{what}: the other stays");

            frames(&mut h, 10); // (not part of the double-click)
            for _ in 0..2 {
                button(&mut h, to, true);
                button(&mut h, to, false);
            }
            frames(&mut h, 3);
            let fitted = shown(&h);
            assert!(close(fitted[ax], start[ax]), "{what}: {:?}, not {:?}", fitted[ax], start[ax]);
            assert!(close(fitted[other], start[other]), "{what}: the other stays");
        }
    }
    auto_y_on(&mut h, id);
}

/// The wheel zooms time over the time scale under a plot as it does over the plot, around the
/// pointer, and leaves the values to Auto Y.
#[test]
fn the_wheel_zooms_time_over_the_time_scale() {
    let mut h = opened(&["copter.bin"]);
    graph(&mut h, "ATT.Roll");
    until(&mut h, "the plot to draw", |a| a.st.shared.view_x.is_some() && a.st.shared.zoom_to.is_none());
    let id = h.state().st.shared.active_plot.expect("an active plot");
    auto_y_on(&mut h, id);
    let tr = plots(h.state()).into_iter().find(|t| t.id == id).and_then(|t| t.transform).expect("drawn");
    let frame = *tr.frame();
    let pos = egui::pos2(frame.left() + frame.width() * 0.25, frame.bottom() + 8.0);
    for modifiers in [egui::Modifiers::NONE, egui::Modifiers::SHIFT] {
        let (a, b) = h.state().st.shared.view_x.unwrap();
        h.event(egui::Event::PointerMoved(pos));
        frames(&mut h, 2);
        h.event(egui::Event::ModifiersChanged(modifiers));
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, 100.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers,
        });
        frames(&mut h, 10);
        h.event(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
        frames(&mut h, 2);
        let (c, d) = h.state().st.shared.view_x.unwrap();
        assert!(d - c < (b - a) * 0.9, "{modifiers:?}: {a}..{b} to {c}..{d}");
        let at = |lo: f64, hi: f64| lo + (hi - lo) * 0.25;
        assert!((at(a, b) - at(c, d)).abs() < (b - a) * 0.005, "{modifiers:?}: around the pointer");
        assert!(plots(h.state()).iter().find(|t| t.id == id).unwrap().auto_y(), "{modifiers:?}");
    }
}

/// Dragging the time scale pans in time without zooming, and a double-click on it fits the
/// time to the plot's data; a value axis scaled by hand keeps its range through both.
#[test]
fn the_time_scale_pans_and_fits() {
    let mut h = opened(&["copter.bin"]);
    h.ctx.options_mut(|o| o.input_options.max_double_click_delay = 0.8);
    graph(&mut h, "ATT.Roll");
    until(&mut h, "the plot to draw", |a| a.st.shared.view_x.is_some() && a.st.shared.zoom_to.is_none());
    let id = h.state().st.shared.active_plot.expect("an active plot");
    auto_y_on(&mut h, id);
    let whole = h.state().st.shared.plot_spans.iter().find(|s| s.0 == id).expect("its data").2;
    let mid = (whole.0 + whole.1) / 2.0;
    h.state_mut().st.shared.zoom(Some((mid - 10.0, mid + 10.0)));
    frames(&mut h, 4);
    fn plot<'a>(h: &'a Harness<'_, App>, id: u64) -> &'a PlotTab {
        plots(h.state()).into_iter().find(|t| t.id == id).unwrap()
    }
    let frame = *plot(&h, id).transform.unwrap().frame();
    let wheel = |h: &mut Harness<'_, App>, pos: egui::Pos2| {
        h.event(egui::Event::PointerMoved(pos));
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, 100.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        });
        frames(h, 10);
    };
    wheel(&mut h, egui::pos2(frame.left() - 20.0, frame.center().y));
    let values = plot(&h, id).axis_shown(0);
    let same = |a: (f64, f64), b: (f64, f64), e: f64| (a.0 - b.0).abs() < e && (a.1 - b.1).abs() < e;
    let button = |h: &mut Harness<'_, App>, pos: egui::Pos2, pressed: bool| {
        let (button, modifiers) = (egui::PointerButton::Primary, egui::Modifiers::NONE);
        h.event(egui::Event::PointerButton { pos, button, pressed, modifiers });
        h.step();
    };
    let pos = egui::pos2(frame.center().x, frame.bottom() + 8.0);
    h.event(egui::Event::PointerMoved(pos));
    frames(&mut h, 2);
    let (a, b) = h.state().st.shared.view_x.unwrap();
    button(&mut h, pos, true);
    let to = pos + egui::vec2(60.0, 0.0);
    h.event(egui::Event::PointerMoved(to));
    frames(&mut h, 2);
    button(&mut h, to, false);
    frames(&mut h, 3);
    let by = (b - a) * 60.0 / frame.width() as f64;
    let now = h.state().st.shared.view_x.unwrap();
    assert!(same(now, (a - by, b - by), 1e-3), "panned: {a}..{b} by {by} to {now:?}");
    assert!(same(plot(&h, id).axis_shown(0), values, 1e-6), "the values stay");
    assert!(h.state().st.shared.view_set && !h.state().st.shared.following);

    frames(&mut h, 10); // (not part of the double-click)
    for _ in 0..2 {
        button(&mut h, to, true);
        button(&mut h, to, false);
    }
    frames(&mut h, 3);
    let now = h.state().st.shared.view_x.unwrap();
    assert!(same(now, whole, 1e-6), "fitted to {whole:?}: {now:?}");
    assert!(same(plot(&h, id).axis_shown(0), values, 1e-6), "the values stay");
}

/// Combining and splitting axes, from the palette and an axis' right-click menu: the axes
/// not involved keep the ranges they were given, also when they are renumbered.
#[test]
fn axes_are_combined_and_split() {
    use crate::plot::AxisAction::{self, *};
    let mut h = opened(&["copter.bin"]);
    graph(&mut h, "ATT.Roll");
    let id = h.state().st.shared.active_plot.expect("an active plot");
    fn plot<'a>(h: &'a Harness<'_, App>, id: u64) -> &'a PlotTab {
        plots(h.state()).into_iter().find(|t| t.id == id).unwrap()
    }
    let axes = |h: &Harness<'_, App>| plot(h, id).series.iter().map(|s| s.axis).collect::<Vec<_>>();
    let set = |h: &mut Harness<'_, App>, to: [usize; 4]| {
        for (s, a) in h.state_mut().plot_mut(id).unwrap().series.iter_mut().zip(to) {
            (s.axis, s.axis_pending) = (a, false);
        }
        frames(h, 3);
    };
    let act = |h: &mut Harness<'_, App>, a: AxisAction| {
        let ctx = h.ctx.clone();
        h.state_mut().run(&ctx, palette::Cmd::OnAxis(a));
        frames(h, 4);
    };
    let close = |a: (f64, f64), b: (f64, f64)| {
        let e = (b.1 - b.0) * 1e-6;
        (a.0 - b.0).abs() < e && (a.1 - b.1).abs() < e
    };
    let ctx = h.ctx.clone();
    for f in ["ATT.Pitch", "BARO.Alt", "BAT.Volt"] {
        let e = h.state_mut().typed(&format!("add {f}")).expect("a line");
        h.state_mut().run(&ctx, e.cmd);
        frames(&mut h, 2);
    }
    until(&mut h, "the series", |a| plots(a).iter().any(|p| p.id == id && p.series.len() == 4));
    series_read(&mut h);
    frames(&mut h, 10);
    for auto_y in [true, false] {
        auto_y_on(&mut h, id);
        set(&mut h, [0, 0, 1, 2]);
        h.state_mut().run(&ctx, palette::Cmd::AutoY(auto_y));
        frames(&mut h, 3);
        let what = format!("Auto Y {auto_y}");
        // Axis 3 (BAT.Volt) scaled by hand: its range is to stay with it.
        let frame = *plot(&h, id).transform.unwrap().frame();
        // (axis 3 is the left side's outer one)
        h.event(egui::Event::PointerMoved(egui::pos2(frame.left() - 80.0, frame.center().y)));
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, 100.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        });
        let fitted = plot(&h, id).axis_shown(2);
        frames(&mut h, 10);
        let volts = plot(&h, id).axis_shown(2);
        assert!(volts.1 - volts.0 < (fitted.1 - fitted.0) * 0.9, "{what}: scaled");
        let (att, alt) = (plot(&h, id).axis_shown(0), plot(&h, id).axis_shown(1));

        act(&mut h, Combine { from: 1, to: 0 });
        assert_eq!(axes(&h), [0, 0, 0, 1], "{what}: axis 3 is now 2");
        assert!(close(plot(&h, id).axis_shown(1), volts), "{what}: with its range");
        let both = plot(&h, id).axis_shown(0);
        assert!(both.0 <= att.0.min(alt.0) + 1.5 && both.1 >= att.1.max(alt.1) - 1.5, "{what}: {both:?}");

        act(&mut h, Split(0));
        assert_eq!(axes(&h), [0, 2, 3, 1], "{what}: the first stays, the others go last");
        assert!(close(plot(&h, id).axis_shown(1), volts), "{what}: still its range");
        assert!(close(plot(&h, id).axis_shown(3), alt), "{what}: BARO.Alt fitted by itself again");

        act(&mut h, Fit(1));
        assert!(close(plot(&h, id).axis_shown(1), fitted), "{what}: fitted");
        // Onto a later axis: that one moves down into the gap.
        act(&mut h, Combine { from: 0, to: 3 });
        assert_eq!(axes(&h), [2, 1, 2, 0], "{what}");
    }
    auto_y_on(&mut h, id);

    // The menu itself, on the left axis.
    set(&mut h, [0, 0, 1, 1]);
    let frame = *plot(&h, id).transform.unwrap().frame();
    let pos = egui::pos2(frame.left() - 20.0, frame.center().y);
    h.event(egui::Event::PointerMoved(pos));
    for pressed in [true, false] {
        let (button, modifiers) = (egui::PointerButton::Secondary, egui::Modifiers::NONE);
        h.event(egui::Event::PointerButton { pos, button, pressed, modifiers });
    }
    frames(&mut h, 3);
    h.get_by_label("Axis 1: ATT.Roll, ATT.Pitch (deg)");
    all_named(&h, "an axis' menu");
    click(&mut h, "Split into one axis per series");
    frames(&mut h, 3);
    assert_eq!(axes(&h), [0, 2, 1, 1]);
}

/// The map's vertical profile: off at first, its cursor is the plots', and a click on it moves
/// that.
#[test]
fn the_vertical_profile_shares_the_cursor() {
    let mut h = opened(&["copter.bin"]);
    open_pane(&mut h, "Map");
    h.state_mut().bring_forward("Map");
    frames(&mut h, 3);
    assert!(h.query_by_label("Vertical profile").is_none());
    h.get_by_label_contains("Layers").click(); // the label has room for its caret
    frames(&mut h, 2);
    menu_item(&mut h, "Vertical profile");
    h.key_press(egui::Key::Escape);
    // Tests have no network: it says so, and shows the altitude.
    until(&mut h, "the terrain to fail", |a| a.st.dem_error.is_some());
    h.get_by_label("No terrain data");

    // Ground 30 m under the track, as if it had loaded (which clears the error).
    h.state_mut().st.dem_error = None;
    let elev = h.state().st.settings.terrain.elevation;
    let track = h.state().st.logs[0].track.clone();
    let ground = track.alt.iter().map(|a| a - 30.0).collect();
    h.state_mut().st.logs[0].set_dem_alt(elev, track.t.clone(), ground);
    let middle = track.t[track.t.len() / 2];
    h.state_mut().st.shared.cursor_t = Some(middle);
    frames(&mut h, 3);
    h.get_by_label_contains("above ground 30.0 m");
    all_named(&h, "the map with its vertical profile");

    let title = h.get_by_label("Vertical profile").rect();
    let map = h.get_by_label_contains("above ground").rect();
    let at = egui::pos2(map.right(), title.bottom() + 50.0);
    h.hover_at(at);
    frames(&mut h, 3);
    let hovered = h.state().st.shared.hover_t.expect("pointing at the profile points at a moment");
    h.drag_at(at);
    h.drop_at(at);
    frames(&mut h, 3);
    assert_eq!(h.state().st.shared.cursor_t, Some(hovered));
    assert_ne!(hovered, middle);

    // Another source, which fails: no ground from the first one is left on show.
    use crate::terrain::source::Elevation;
    let other = Elevation::ALL.into_iter().find(|e| *e != elev).unwrap();
    assert!(h.query_by_label("No terrain data").is_none());
    assert!(h.state().st.map.profile.has_ground());
    h.state_mut().st.settings.terrain.elevation = other;
    until(&mut h, "the other source to fail", move |a| a.st.dem_error.as_ref().is_some_and(|e| e.1 == other));
    h.get_by_label("No terrain data");
    assert!(h.query_by_label_contains("above ground").is_none());
    assert!(!h.state().st.map.profile.has_ground());

    // Back to the first, still loaded: its ground again, and no warning.
    h.state_mut().st.settings.terrain.elevation = elev;
    frames(&mut h, 3);
    assert!(h.query_by_label("No terrain data").is_none());
    h.get_by_label_contains("above ground 30.0 m");
    assert!(h.state().st.map.profile.has_ground());
}

/// The map's vertical profile shows the distance flown in the plots' time range; the wheel over
/// it moves the plots, not the map; its menu plots it.
#[test]
fn the_vertical_profile_is_linked_to_time() {
    let mut h = opened(&["copter.bin"]);
    graph(&mut h, "ATT.Roll");
    open_pane(&mut h, "Map");
    h.state_mut().bring_forward("Map");
    h.state_mut().st.map.show_profile = true;
    let elev = h.state().st.settings.terrain.elevation;
    let track = h.state().st.logs[0].track.clone();
    h.state_mut().st.logs[0].set_dem_alt(elev, track.t.clone(), track.alt.iter().map(|a| a - 30.0).collect());
    until(&mut h, "the plots to draw", |a| a.st.shared.view_x.is_some() && a.st.shared.zoom_to.is_none());
    frames(&mut h, 5);
    let width = |h: &Harness<'_, App>| h.state().st.map.profile.shown().0.width();
    let view = |h: &Harness<'_, App>| h.state().st.shared.view_x.unwrap();
    let whole = width(&h);

    // Zooming time narrows the distance.
    let (a, b) = view(&h);
    let mid = (track.t[0] + track.t[track.t.len() - 1]) / 2.0;
    h.state_mut().st.shared.zoom(Some((mid - (b - a) / 8.0, mid + (b - a) / 8.0)));
    frames(&mut h, 6);
    let narrow = width(&h);
    assert!(narrow < whole * 0.9, "{whole} to {narrow}");
    h.state_mut().st.fit_all_plots();
    frames(&mut h, 6);
    assert!((width(&h) - whole).abs() < whole * 1e-6, "and back");

    // The wheel over the profile zooms the time, and leaves the map.
    let wheel = |h: &mut Harness<'_, App>, pos: egui::Pos2| {
        h.event(egui::Event::PointerMoved(pos));
        frames(h, 2);
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, 100.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        });
        frames(h, 10);
    };
    let (before, map_zoom) = (view(&h), h.state().st.map.zoom_level());
    let at = h.state().st.map.profile.shown().1.center();
    wheel(&mut h, at);
    let after = view(&h);
    assert!(after.1 - after.0 < before.1 - before.0, "{before:?} to {after:?}");
    assert!(width(&h) < whole * 0.9);
    assert_eq!(h.state().st.map.zoom_level(), map_zoom, "over the profile");
    let toolbar = h.get_by_label("Follow").rect().center();
    wheel(&mut h, toolbar);
    assert_eq!(h.state().st.map.zoom_level(), map_zoom, "over the toolbar");
    let over_map = egui::pos2(at.x, h.get_by_label("Vertical profile").rect().top() - 60.0);
    wheel(&mut h, over_map);
    assert!(h.state().st.map.zoom_level() > map_zoom, "over the map");

    // At the least distance, which a short time in the plots gives, it still pans, every step of
    // the way (in feet: converting them rounds).
    h.state_mut().st.settings.units.length = crate::units::Length::Feet;
    h.state_mut().st.shared.zoom(Some((mid, mid + 0.1)));
    frames(&mut h, 6);
    let nearest = width(&h);
    let button = |h: &mut Harness<'_, App>, pos: egui::Pos2, pressed: bool| {
        let (button, modifiers) = (egui::PointerButton::Primary, egui::Modifiers::NONE);
        h.event(egui::Event::PointerButton { pos, button, pressed, modifiers });
        h.step();
    };
    button(&mut h, at, true);
    h.event(egui::Event::PointerMoved(at - egui::vec2(20.0, 0.0)));
    frames(&mut h, 3);
    for k in 2..40 {
        let from = h.state().st.map.profile.shown().0.min()[0];
        h.event(egui::Event::PointerMoved(at - egui::vec2(20.0 + 3.0 * k as f32, 0.0)));
        frames(&mut h, 3);
        let to = h.state().st.map.profile.shown().0.min()[0];
        assert!(to > from, "step {k}: {from} to {to}");
    }
    button(&mut h, at - egui::vec2(137.0, 0.0), false);
    assert!((width(&h) - nearest).abs() < nearest * 1e-6, "as wide");

    // Its menu.
    for pressed in [true, false] {
        let (button, modifiers) = (egui::PointerButton::Secondary, egui::Modifiers::NONE);
        h.event(egui::Event::PointerMoved(at));
        h.event(egui::Event::PointerButton { pos: at, button, pressed, modifiers });
        h.step();
    }
    frames(&mut h, 2);
    click(&mut h, "Plot altitude and terrain");
    until(&mut h, "both to be plotted", |a| {
        let has = |e: &str| plots(a).iter().any(|p| p.series.iter().any(|s| s.expr == e));
        has("POS.Alt") && has("DEM.Alt") && has("ATT.Roll")
    });
}

/// The 3D view has the vertical profile too, off at first and apart from the map's: both at once
/// share the cursor, and it stays as logged with Start on ground on.
#[test]
fn the_3d_view_has_a_vertical_profile() {
    let mut h = opened(&["copter.bin"]);
    graph(&mut h, "ATT.Roll");
    let elev = h.state().st.settings.terrain.elevation;
    let track = h.state().st.logs[0].track.clone();
    h.state_mut().st.logs[0].set_dem_alt(elev, track.t.clone(), track.alt.iter().map(|a| a - 30.0).collect());
    h.state_mut().st.shared.cursor_t = Some(track.t[track.t.len() / 2]);
    open_pane(&mut h, "3D view");
    h.state_mut().bring_forward("3D view");
    frames(&mut h, 3);
    assert!(h.query_by_label("Vertical profile").is_none());
    h.get_by_label_contains("Layers").click(); // the label has room for its caret
    frames(&mut h, 2);
    menu_item(&mut h, "Vertical profile");
    h.key_press(egui::Key::Escape);
    frames(&mut h, 5);
    assert!(!h.state().st.map.show_profile, "the map's is its own");
    h.get_by_label_contains("above ground 30.0 m");
    all_named(&h, "the 3D view with its vertical profile");
    h.state_mut().st.view3d.start_on_ground = true;
    frames(&mut h, 3);
    h.get_by_label_contains("above ground 30.0 m");

    // Pointing at it points everywhere; a click puts the cursor there.
    let at = h.state().st.view3d.profile.shown().1.center() - egui::vec2(60.0, 0.0);
    h.hover_at(at);
    frames(&mut h, 3);
    let hovered = h.state().st.shared.hover_t.expect("a moment");
    h.drag_at(at);
    h.drop_at(at);
    frames(&mut h, 3);
    assert_eq!(h.state().st.shared.cursor_t, Some(hovered));

    // The map beside it, with its own.
    let ctx = h.ctx.clone();
    h.state_mut().run(&ctx, palette::Cmd::MapProfile);
    frames(&mut h, 3);
    h.state_mut().pop_out(TabKey::of(&Tab::View3D));
    frames(&mut h, 5);
    let st = &h.state().st;
    assert_eq!(st.map.profile.shown().0.range_x(), st.view3d.profile.shown().0.range_x(), "one range");
}
