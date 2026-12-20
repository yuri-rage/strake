#!/usr/bin/env python3
"""Generate log_docs.tsv: descriptions and units of DataFlash log messages and fields.

Reads ArduPilot's published LogMessages.xml for each vehicle (download them from
https://autotest.ardupilot.org/LogMessages/<Vehicle>/LogMessages.xml) and writes one
line per message and per field:

    vehicles <TAB> message <TAB> field <TAB> units <TAB> description

`field` is empty for a message's own description. `vehicles` is `*` for the text most
vehicles share, or a comma-separated list for those that document it differently.

Usage: gen_log_docs.py DIR_WITH_<Vehicle>.xml > log_docs.tsv
"""

import collections
import sys
import xml.etree.ElementTree as ET

VEHICLES = ["Copter", "Plane", "Rover", "Sub", "Tracker", "Blimp"]


def clean(s):
    return " ".join((s or "").split())


def main(folder):
    docs = collections.OrderedDict()
    for v in VEHICLES:
        root = ET.parse(f"{folder}/{v}.xml").getroot()
        for m in root.iter("logformat"):
            name = m.get("name")
            docs.setdefault((name, ""), {})[v] = ("", clean(m.findtext("description")))
            for f in m.iter("field"):
                key = (name, f.get("name"))
                docs.setdefault(key, {})[v] = (clean(f.get("units")), clean(f.findtext("description")))
    print("# Descriptions and units of ArduPilot DataFlash log messages and fields, from its")
    print("# published LogMessages.xml (generated from ArduPilot source; GPL-3.0).")
    print("# Made by gen_log_docs.py: vehicles, message, field, units, description.")
    for (msg, field), per in sorted(docs.items()):
        by_value = collections.defaultdict(list)
        for v, value in per.items():
            by_value[value].append(v)
        common = max(by_value.items(), key=lambda kv: len(kv[1]))[0]
        for value, vs in sorted(by_value.items(), key=lambda kv: kv[0] != common):
            if not value[1] and not value[0]:
                continue
            who = "*" if value == common else ",".join(vs)
            print("\t".join([who, msg, field, value[0], value[1]]))


if __name__ == "__main__":
    main(sys.argv[1])
