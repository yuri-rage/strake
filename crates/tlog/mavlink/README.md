# Bundled MAVLink definitions

These XML files are the fallback MAVLink definitions compiled into Strake. They are a copy of `message_definitions/v1.0` from [ArduPilot/mavlink](https://github.com/ArduPilot/mavlink); the commit is `BUNDLED_VERSION` in `../src/lib.rs`.

They are **not** covered by this crate's MIT/Apache-2.0 license. They keep the MAVLink project's license, LGPL-3 (see `COPYING`). They are embedded only with the `bundled-definitions` feature, which is on by default. A project that wants none of them in its binary can depend on `tlog` with `default-features = false` and load definitions at runtime with `Dialect::from_dir`. Users can replace them without rebuilding: Strake loads a downloaded set or a folder of their own in preference to these.
