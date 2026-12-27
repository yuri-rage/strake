//! Names for fields that hold discrete values: enumerations (GPS fix type, mode reason…)
//! and bitmasks (EKF status flags, arming checks…).

use std::collections::HashMap;
use std::sync::Arc;

/// An enum or bitmask value as written in metadata XML: decimal, or `0x…`/`0b…`
/// (either case of prefix, optionally negated). A hex or binary value is a bit pattern:
/// `0x8000000000000000` is bit 63.
pub fn parse_enum_value(s: &str) -> Option<i64> {
    let s = s.trim();
    let lower = s.to_ascii_lowercase();
    let (neg, body) = match lower.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, lower.as_str()),
    };
    let radix = |digits: &str, r: u32| {
        // from_str_radix would take a sign of its own ("0x-5"): digits only.
        (!digits.is_empty() && digits.chars().all(|c| c.is_digit(r))).then(|| u64::from_str_radix(digits, r).ok())?
    };
    let bits = if let Some(h) = body.strip_prefix("0x") {
        radix(h, 16)?
    } else if let Some(b) = body.strip_prefix("0b") {
        radix(b, 2)?
    } else {
        return s.parse().ok(); // decimal, sign included: i64::MIN fits, "--5" doesn't
    };
    if neg {
        i64::try_from(-(bits as i128)).ok()
    } else {
        Some(bits as i64)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct EnumValue {
    /// The value, or for a bitmask the bit's mask (e.g. 8 for bit 3).
    pub value: i64,
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EnumTable {
    /// Source name, e.g. `AP_GPS_FixType` or `GPS_FIX_TYPE`.
    pub name: String,
    pub bitmask: bool,
    /// Sorted by value, one entry per value: `entry` searches it. Private so that holds;
    /// build tables with `new` and read them with `values`.
    values: Vec<EnumValue>,
}

/// Field tables keyed by (message base name, field name), e.g. ("GPS", "Status").
pub type FieldEnums = HashMap<(String, String), Arc<EnumTable>>;

impl EnumTable {
    pub fn new(name: impl Into<String>, bitmask: bool, mut values: Vec<EnumValue>) -> Self {
        values.sort_by_key(|v| v.value);
        values.dedup_by_key(|v| v.value);
        EnumTable { name: name.into(), bitmask, values }
    }

    /// The entries, sorted by value.
    pub fn values(&self) -> &[EnumValue] {
        &self.values
    }

    /// Value table from (value, name) pairs, e.g. a vehicle's flight modes.
    pub fn from_pairs(name: impl Into<String>, pairs: &[(u32, &str)]) -> Self {
        let values =
            pairs.iter().map(|(v, n)| EnumValue { value: *v as i64, name: n.to_string(), description: String::new() });
        EnumTable::new(name, false, values.collect())
    }

    /// The whole-number value of `v`, if it is one.
    fn int(v: f64) -> Option<i64> {
        (v.is_finite() && v.fract() == 0.0 && v.abs() < 9.0e18).then_some(v as i64)
    }

    /// The entry for an enumerated value.
    pub fn entry(&self, v: f64) -> Option<&EnumValue> {
        let v = Self::int(v)?;
        self.values.binary_search_by_key(&v, |e| e.value).ok().map(|i| &self.values[i])
    }

    /// The bits of a bitmask value. A negative value is taken as a signed 32-bit field
    /// with its top bit set (its bits as an unsigned 32-bit number); any other negative or
    /// non-integer value has no bits.
    fn bits(v: f64) -> Option<u64> {
        match Self::int(v)? {
            v if v >= 0 => Some(v as u64),
            v if v >= i32::MIN as i64 => Some(v as i32 as u32 as u64),
            _ => None,
        }
    }

    /// The flags set in a bitmask value, and any bits left over that have no name.
    pub fn flags(&self, v: f64) -> (Vec<&EnumValue>, u64) {
        let Some(bits) = Self::bits(v) else { return (Vec::new(), 0) };
        let set: Vec<&EnumValue> =
            self.values.iter().filter(|e| e.value != 0 && bits & e.value as u64 == e.value as u64).collect();
        let named = set.iter().fold(0u64, |m, e| m | e.value as u64);
        (set, bits & !named)
    }

    /// Every flag of a bitmask table with whether `v` sets it, in table order, and any bits
    /// left over that have no name. `None` for a value that isn't a bitmask value, or a
    /// table that isn't a bitmask.
    pub fn flag_states(&self, v: f64) -> Option<(Vec<(bool, &EnumValue)>, u64)> {
        let bits = Self::bits(v).filter(|_| self.bitmask)?;
        let flags: Vec<(bool, &EnumValue)> =
            self.values.iter().filter(|e| e.value != 0).map(|e| (bits & e.value as u64 == e.value as u64, e)).collect();
        // Only set flags name their bits: a multi-bit flag partly set leaves its set bits
        // over, as in `flags`.
        let named = flags.iter().filter(|(on, _)| *on).fold(0u64, |m, (_, e)| m | e.value as u64);
        Some((flags, bits & !named))
    }

    /// Short text for a value: the entry's name, or the set flags joined by `|`.
    /// `None` when the value has no name (unknown value, not a whole number).
    pub fn label(&self, v: f64) -> Option<String> {
        if self.bitmask {
            let bits = Self::bits(v)?;
            let (set, rest) = self.flags(v);
            if bits == 0 {
                return Some("none".into());
            }
            let mut parts: Vec<String> = set.iter().map(|e| e.name.clone()).collect();
            if rest != 0 {
                parts.push(format!("0x{rest:X}"));
            }
            Some(parts.join("|"))
        } else {
            self.entry(v).map(|e| e.name.clone())
        }
    }

    /// Several lines describing a value, for a tooltip.
    pub fn describe(&self, v: f64) -> String {
        let line = |e: &EnumValue| {
            if e.description.is_empty() {
                e.name.clone()
            } else {
                format!("{}: {}", e.name, e.description)
            }
        };
        if self.bitmask {
            if Self::bits(v).is_none() {
                return format!("{} (bitmask)\n{} is not a bitmask value", self.name, crate::fmt_num(v));
            }
            let (set, rest) = self.flags(v);
            let mut out: Vec<String> = set.into_iter().map(line).collect();
            if rest != 0 {
                out.push(format!("unnamed bits 0x{rest:X}"));
            }
            if out.is_empty() {
                out.push("no flags set".into());
            }
            format!("{} (bitmask)\n{}", self.name, out.join("\n"))
        } else {
            match self.entry(v) {
                Some(e) => format!("{}\n{}", self.name, line(e)),
                None => format!("{}\n{} has no name", self.name, crate::fmt_num(v)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(value: i64, name: &str) -> EnumValue {
        EnumValue { value, name: name.into(), description: String::new() }
    }

    #[test]
    fn values_and_flags() {
        let fix = EnumTable::new("Fix", false, vec![ev(6, "RTK_FIXED"), ev(0, "NO_GPS"), ev(3, "FIX_3D")]);
        assert_eq!(fix.label(3.0).as_deref(), Some("FIX_3D"));
        assert_eq!(fix.label(4.0), None);
        assert_eq!(fix.label(3.5), None);
        assert_eq!(fix.label(f64::NAN), None);
        let ss = EnumTable::new("SS", true, vec![ev(1, "ATT"), ev(2, "VEL_H"), ev(8, "POS_H")]);
        assert_eq!(ss.label(11.0).as_deref(), Some("ATT|VEL_H|POS_H"));
        assert_eq!(ss.label(0.0).as_deref(), Some("none"));
        assert_eq!(ss.label(17.0).as_deref(), Some("ATT|0x10"));
        assert!(ss.describe(3.0).contains("VEL_H"));
        // Every flag, set or not, and the bits left over.
        let (states, rest) = ss.flag_states(17.0).unwrap();
        let states: Vec<(bool, &str)> = states.iter().map(|(on, e)| (*on, e.name.as_str())).collect();
        assert_eq!(states, [(true, "ATT"), (false, "VEL_H"), (false, "POS_H")]);
        assert_eq!(rest, 0x10);
        assert!(ss.flag_states(2.5).is_none() && fix.flag_states(3.0).is_none());
        // A two-bit flag partly set: clear, and its set bit left over (as `label` says).
        let multi = EnumTable::new("M", true, vec![ev(3, "BOTH"), ev(4, "C")]);
        let (states, rest) = multi.flag_states(1.0).unwrap();
        assert_eq!(states.iter().map(|(on, _)| *on).collect::<Vec<_>>(), [false, false]);
        assert_eq!(rest, 1);
        assert_eq!(multi.label(1.0).as_deref(), Some("0x1"));
        // Not bitmask values: no flags, and said so.
        for v in [f64::NAN, 2.5, -1e12] {
            assert_eq!(ss.label(v), None);
            assert!(ss.describe(v).contains("not a bitmask value"), "{v}");
        }
        // A signed 32-bit field with its top bit set, and a bit-63 flag.
        let hi = EnumTable::new("HI", true, vec![ev(1 << 31, "TOP"), ev(1, "LOW"), ev(i64::MIN, "B63")]);
        assert_eq!(hi.label(i32::MIN as f64 + 1.0).as_deref(), Some("LOW|TOP"));
    }

    #[test]
    fn value_literals() {
        assert_eq!(parse_enum_value("42"), Some(42));
        assert_eq!(parse_enum_value("0x1F"), Some(31));
        assert_eq!(parse_enum_value("0X1f"), Some(31));
        assert_eq!(parse_enum_value("0b101"), Some(5));
        assert_eq!(parse_enum_value(" -3 "), Some(-3));
        assert_eq!(parse_enum_value("2**3"), None);
        assert_eq!(parse_enum_value("--5"), None);
        assert_eq!(parse_enum_value("-9223372036854775808"), Some(i64::MIN));
        assert_eq!(parse_enum_value("--9223372036854775808"), None);
        assert_eq!(parse_enum_value("0x8000000000000000"), Some(i64::MIN)); // bit 63
        assert_eq!(parse_enum_value("-0x10"), Some(-16));
        assert_eq!(parse_enum_value("0x-5"), None);
        assert_eq!(parse_enum_value("0x+5"), None);
        assert_eq!(parse_enum_value("0x"), None);
        assert_eq!(parse_enum_value("-0xFFFFFFFFFFFFFFFF"), None);
    }
}
