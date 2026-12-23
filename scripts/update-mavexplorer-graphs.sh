#!/usr/bin/env bash
# Refresh MAVExplorer's graph files (crates/strake/data/mavexplorer/*.xml) from a MAVProxy
# release on GitHub.
#
#   scripts/update-mavexplorer-graphs.sh TAG     e.g. v1.8.75
#
# Then update the version in crates/strake/data/mavexplorer/README.md and run the tests.
set -euo pipefail
tag=${1:?usage: $0 TAG (a MAVProxy release tag, e.g. v1.8.75)}
dir=$(cd "$(dirname "$0")/.." && pwd)/crates/strake/data/mavexplorer
for f in ekf3Graphs.xml ekfGraphs.xml mavgraphs.xml mavgraphs2.xml; do
    curl -fsSL "https://raw.githubusercontent.com/ArduPilot/MAVProxy/$tag/MAVProxy/tools/graphs/$f" -o "$dir/$f.new"
    mv "$dir/$f.new" "$dir/$f"
done
echo "Updated $dir from $tag"
