# CLAUDE.md

Strake is a desktop viewer for ArduPilot logs (DataFlash `.bin`/`.log`, MAVLink `.tlog`,
CSV), written in Rust with egui. `docs/development.md` covers building, tests and
screenshots; `docs/` is the user manual.

Design philosophy: Mission Planner's ease of use with parity or better against MAVExplorer's rich feature set, along with playback features that improve upon plot.ardupilot.org, and select, applicable feature parity or better with PlotJuggler. Parity or better with applicable WebTools at firmware.ardupilot.org. Improve upon legacy tools, UX, and features whenever possible. Feature-complete and useful comes first; install friction and code signing can wait.

## Layout

- `crates/strake`: the app (GPL-3.0-or-later), plus `strake-convert` and `strake-dump`.
  One module per pane (`map.rs`, `spectrum.rs`, …); `app.rs` holds the dock and menus,
  `app/actions.rs` the actions shared by menus and the command palette, `state.rs` the
  shared state.
- `crates/logcore`, `dataflash`, `tlog`, `csvlog`, `expr`: reusable libraries (MIT or
  Apache-2.0). Keep app concerns out of them.
- `testdata/logs`: small SITL logs used by the tests (`testdata/README.md`).
- `sample-logs/` (git-ignored): larger real and SITL logs for manual checks and benchmarks.

## Building and checking

- Build in the repo's own `target/` (one Cargo build folder for this workspace takes
  7–25 GB). Never set `CARGO_TARGET_DIR` to a scratchpad or `/tmp`: those folders sit on the
  main disk and may become stale, resulting in unnecessary disk use. If a separate build is
  truly needed (a worktree, a second feature set), use `target/wt/<name>` and delete it when
  done.
- Before pushing a branch, run all three and fix what they report:
  - `cargo fmt --check`
  - `cargo clippy --workspace --all-targets -- -D warnings`
  - `cargo test --workspace`
- The macOS CI job often fails to get a runner. A macOS runner timeout doesn't block a
  merge (which still needs an OK). Run a watchdog for release builds, and re-trigger timed
  out macOS jobs until they pass.
- Nix: use the git-tracked flake (`nix develop`), never `nix develop path:.`, which copies
  `target/` into the store. A new file the flake needs must be known to git first
  (`git add -N`).

## Large logs

- Logs of 4–8 GB must open without holding everything in RAM. `.bin` fields are decoded
  when first read (`Column::Lazy`, on a worker for plots), never all on open; keep it that
  way in new code.
- Check open time with `STRAKE_TIMING=1` (`docs/development.md`, Open timing) on the large
  logs in `sample-logs/`.

## Tests

- `STRAKE_BLESS=1 cargo test -p strake test_logs` rewrites `testdata/expected` after a change
  that is meant to alter what a log reads as. Read the diff before committing it.
- Tests use their own settings folders (`dirs.rs`), never the user's, and never the network.
- Logs committed for CI are generated in SITL (`scripts/sitl-test-logs`) and kept small.
  Never commit real or downloaded logs: they hold locations and vehicle identities.
- Never loosen a test to get past a discrepancy. Find out which side is wrong, and raise it
  if it isn't clear.
- When matching another tool (MAVExplorer, WebTools, Mission Planner), check its source
  (pymavlink, MAVProxy, ArduPilot firmware) and compare results on sample logs, rather than
  working from memory.

## Exports and privacy

- Exports write real data when the user asks for it: slices, text logs, KML and the like
  keep what the log holds.
- Anonymizing is the exception, and there a leak defeats the purpose: anything that could
  identify a place, a vehicle or a person is removed or moved, or left out by default
  (notes are off unless chosen). A field it can't classify is zeroed and listed, not kept.
- An export with an option off holds nothing of Strake's (no notes records).

## UI design

The panes and menus were decluttered (PRs #29–#37) on these grounds; keep new UI in line:

- Every action stays reachable by name in the command palette, so controls can move off the
  main screen without being lost (novice-to-expert transition: Cockburn et al. 2014).
- Users control what is shown: things can be collapsed or switched off, but the UI never
  hides or rearranges itself based on use (adaptable over adaptive: Findlater & McGrenere
  2004).
- Fewer distinct looks and colors competing for attention (feature congestion: Rosenholtz
  et al. 2007); one look per kind of control; related controls in labeled groups (Gestalt).
- Overview first, zoom and filter, details on demand (Shneiderman); progressive disclosure;
  ink on data, not chrome (Tufte's data-ink ratio, Few); calm high-performance HMI practice
  (ISA-101), where color draws the eye only to what matters; Nielsen's usability
  heuristics.
- Plot colors stay distinguishable for color-blind readers, tested by simulating protanopia
  and deuteranopia (Machado et al. 2009).

References (checked 2026-12-23):

- A. Cockburn, C. Gutwin, J. Scarr, S. Malacria, "Supporting Novice to Expert Transitions in
  User Interfaces," ACM Computing Surveys 47(2), article 31, 2014. doi:10.1145/2659796
- L. Findlater, J. McGrenere, "A Comparison of Static, Adaptive, and Adaptable Menus,"
  CHI 2004, pp. 89–96. doi:10.1145/985692.985704
- R. Rosenholtz, Y. Li, L. Nakano, "Measuring Visual Clutter," Journal of Vision 7(2):17,
  2007. doi:10.1167/7.2.17
- G. M. Machado, M. M. Oliveira, L. A. F. Fernandes, "A Physiologically-based Model for
  Simulation of Color Vision Deficiency," IEEE TVCG 15(6), pp. 1291–1298, 2009.
  doi:10.1109/TVCG.2009.113
- B. Shneiderman, "The Eyes Have It: A Task by Data Type Taxonomy for Information
  Visualizations," IEEE Symposium on Visual Languages, 1996, pp. 336–343.
  doi:10.1109/VL.1996.545307
- E. Tufte, *The Visual Display of Quantitative Information*, Graphics Press, 1983.
- S. Few, *Information Dashboard Design: The Effective Visual Communication of Data*,
  O'Reilly, 2006.
- ANSI/ISA-101.01-2015, *Human Machine Interfaces for Process Automation Systems*.
- J. Nielsen, "Heuristic Evaluation," in J. Nielsen, R. L. Mack (eds.), *Usability
  Inspection Methods*, Wiley, 1994 (the ten heuristics; current wording at
  nngroup.com/articles/ten-usability-heuristics).

## Writing

- Write and respond in ISO 24495-1:2023 plain language to the max extent practical
- American spelling, plain technical English, in code, comments, UI text and docs. Keep
  ArduPilot's own names (messages, fields, parameters) exactly as logged.
- A user-visible change updates both the manual in `docs/` and the in-app help
  (`crates/strake/src/help.rs`).
- No backward-compatibility shims or "changed in version" notes: pick the clean design.
- Analysis tools show data and let the user judge. Don't add automatic verdicts ("this
  flight has a vibration problem").

## Work in progress

- `TODO.md` (untracked) is the running plan: mark items done, with their PR, as they land.
- Each change goes on its own branch from `master` as a PR. Merge only when
  asked.
- Each PR gets exactly one label (it sorts the release notes). Merge by rebase, after the
  user's OK.
- Stacked PRs (one based on another's branch) are merged with GitHub's merge-async REST API,
  not `gh pr merge`.
- To test several open PRs together in the GUI, cherry-pick them onto a local `testing`
  branch (never pushed).
