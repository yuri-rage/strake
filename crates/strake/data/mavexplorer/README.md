# MAVExplorer's graphs

`ekf3Graphs.xml`, `ekfGraphs.xml`, `mavgraphs.xml` and `mavgraphs2.xml` are MAVExplorer's
built-in graph definitions, copied unchanged from MAVProxy 1.8.75
(`MAVProxy/tools/graphs/`, <https://github.com/ArduPilot/MAVProxy>). MAVProxy is licensed
under the GNU General Public License v3; so are these files.

Strake shows them under **Presets → MAVExplorer**, filtered to the open log as all presets
are. A few mistakes that keep graphs from ever plotting (a stray parenthesis, a wrong IMU
number, a function defined nowhere) are corrected as the files are read, by
`upstream_corrections` in `crates/strake/src/presets.rs`; the files themselves stay as
MAVProxy has them. The same fixes are proposed upstream in ArduPilot/MAVProxy#1836. To refresh them from a MAVProxy release, run `scripts/update-mavexplorer-graphs.sh TAG`
(for example `v1.8.75`) and update the version above.
