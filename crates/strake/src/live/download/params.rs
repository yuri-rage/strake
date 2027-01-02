//! Every parameter of the vehicle, over MAVLink FTP: ArduPilot packs them, with their
//! defaults, into a file made as it is read (`@PARAM/param.pck`, `AP_Filesystem_Param.cpp`),
//! as MAVProxy fetches them. A few tens of kilobytes, where PARAM_REQUEST_LIST takes a message
//! for each, and has no defaults.
//!
//! What the firmware does, and how this works with it:
//! - The size it gives on opening is an estimate (12 bytes a parameter): the file ends where
//!   a read says so, or brings less than a whole block.
//! - Every read of a file must ask for the same number of bytes ([`BLOCK`]): padding keeps a
//!   value from crossing a block's edge, so a block read again is the same.
//! - It is one burst, and the blocks lost on the way are read again one by one.
//!
//! It shares the log downloads' session handling, and the two take turns. It is small, so it
//! is allowed while armed, as listing the logs is.

use super::*;
use std::collections::BTreeMap;

const PATH: &str = "@PARAM/param.pck?withdefaults=1";
/// Times the file is opened again (a session ended on the vehicle) before giving up.
const OPENS: u32 = 3;
/// A burst quiet for this long has ended.
const QUIET: Duration = Duration::from_millis(1500);

/// The download of the vehicle's parameters, as the app and the link's thread share it. The
/// app asks with `Wanted`, and stops it with `Idle`.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum ParamsState {
    #[default]
    Idle,
    Wanted,
    /// Bytes received, and about how many there are.
    Running {
        got: u64,
        about: u64,
    },
    Done,
    Failed(String),
}

impl ParamsState {
    pub fn active(&self) -> bool {
        matches!(self, ParamsState::Wanted | ParamsState::Running { .. })
    }
}

/// A parameter as the file has it.
#[derive(Clone, Debug, PartialEq)]
pub struct VehicleParam {
    pub name: String,
    pub value: f64,
    /// None from firmware that doesn't give defaults.
    pub default: Option<f64>,
    /// Its MAV_PARAM_TYPE.
    kind: u8,
}

impl VehicleParam {
    /// The PARAM_VALUE payload that says the same: value, count, index, name, type.
    pub fn param_value(&self, index: usize, count: usize) -> Vec<u8> {
        let mut p = (self.value as f32).to_le_bytes().to_vec();
        p.extend((count as u16).to_le_bytes());
        p.extend((index as u16).to_le_bytes());
        let mut name = self.name.as_bytes().to_vec();
        name.resize(16, 0);
        p.extend(name);
        p.push(self.kind);
        p
    }
}

enum Step {
    Open(Waiting),
    /// A burst, and when it last brought anything.
    Burst(Instant),
    Reads(Vec<Waiting>),
    /// To decide.
    Next,
    Failed(String),
}

pub(super) struct Fetch {
    pub session: u8,
    step: Step,
    opens: u32,
    /// The blocks received, by number.
    blocks: BTreeMap<u64, Vec<u8>>,
    /// The file's length, once its end was seen.
    end: Option<u64>,
    about: u64,
    last_new: Instant,
}

impl Fetch {
    fn take(&mut self, ofs: u64, data: &[u8], now: Instant) {
        if data.is_empty() || !ofs.is_multiple_of(BLOCK) {
            return;
        }
        if data.len() < BLOCK as usize {
            self.end = Some(ofs + data.len() as u64);
        }
        if self.blocks.insert(ofs / BLOCK, data.to_vec()).is_none() {
            self.last_new = now;
        }
    }

    /// The end of the file, said at `at`. Ignored when it can't be: with bytes past it, or
    /// before the block just ahead of it came, which may be a short one.
    fn ended(&mut self, at: u64) {
        let fits = if at.is_multiple_of(BLOCK) {
            at > 0 && self.blocks.get(&(at / BLOCK - 1)).is_some_and(|d| d.len() == BLOCK as usize)
        } else {
            self.blocks.keys().all(|b| b * BLOCK < at)
        };
        if self.end.is_none() && fits {
            self.end = Some(at);
        }
    }

    /// The blocks still missing, once the end is known.
    fn missing(&self) -> Option<impl Iterator<Item = u64> + '_> {
        Some((0..self.end?.div_ceil(BLOCK)).filter(|b| !self.blocks.contains_key(b)))
    }

    pub fn on_frame(&mut self, r: &Packet, now: Instant) {
        match r.req_opcode {
            op::OPEN_RO => {
                let Step::Open(w) = &mut self.step else { return };
                if !w.answered_by(r) {
                    return;
                }
                match r.error() {
                    None => {
                        let d = |i: usize| r.data.get(i).copied().unwrap_or(0);
                        self.about = u32::from_le_bytes([d(0), d(1), d(2), d(3)]) as u64;
                        self.last_new = now;
                        self.step = Step::Next;
                    }
                    Some(err::FAIL | err::INVALID_SESSION | err::NO_SESSIONS) => {
                        if !w.wait_busy(now) {
                            self.step = Step::Failed(BUSY.into());
                        }
                    }
                    Some(e) => {
                        self.step = Step::Failed(format!(
                            "the vehicle doesn't offer its parameters over MAVLink FTP ({})",
                            describe(e)
                        ))
                    }
                }
            }
            op::BURST | op::READ => {
                match r.error() {
                    None => self.take(r.offset as u64, &r.data, now),
                    Some(err::EOF) => {
                        // (a read's end is where it was asked for)
                        let asked = match &self.step {
                            Step::Reads(ws) => ws.iter().find(|w| w.answered_by(r)).map(|w| w.pkt.offset),
                            _ => None,
                        };
                        self.ended(asked.unwrap_or(r.offset) as u64);
                    }
                    // The session was ended (idle while the link was out).
                    Some(_) => self.step = Step::Failed(String::new()),
                }
                match &mut self.step {
                    Step::Burst(_) if r.burst_complete || r.error().is_some() => self.step = Step::Next,
                    Step::Burst(at) => *at = now,
                    Step::Reads(ws) => ws.retain(|w| !w.answered_by(r)),
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

impl Engine {
    /// Whether the parameters are being fetched, or are to be now: asked for, with nothing
    /// of the logs under way.
    pub(super) fn params_turn(&self, sh: &Downloads) -> bool {
        self.params.is_some()
            || matches!(sh.params, ParamsState::Running { .. })
            || (sh.params == ParamsState::Wanted && !sh.busy())
    }

    fn open_params(&mut self, opens: u32, now: Instant, out: &mut Vec<Request>) {
        let session = self.new_session();
        let w = self.send(Packet::path(op::OPEN_RO, 0, PATH).in_session(session), now, out);
        self.params = Some(Fetch {
            session,
            step: Step::Open(w),
            opens,
            blocks: BTreeMap::new(),
            end: None,
            about: 0,
            last_new: now,
        });
    }

    /// What the parameters' download sends now; while it has its turn, nothing else is asked.
    pub(super) fn step_params(&mut self, sh: &mut Downloads, now: Instant) -> Vec<Request> {
        let mut out = Vec::new();
        if !sh.params.active() {
            // Stopped by the app.
            if let Some(f) = self.params.take() {
                self.terminate(f.session, now, &mut out);
            }
            return out;
        }
        // An earlier run's sessions first, as before the logs.
        match &mut self.reset {
            Reset::No => {
                let w = self.send(Packet::new(op::RESET, 0, Vec::new()), now, &mut out);
                self.reset = Reset::Asked(w);
                return out;
            }
            Reset::Asked(w) => {
                if w.retry(now, &mut out) {
                    return out;
                }
                self.reset = Reset::Done;
            }
            Reset::Done => {}
        }
        let Some(mut f) = self.params.take() else {
            self.open_params(1, now, &mut out);
            sh.params = ParamsState::Running { got: 0, about: 0 };
            return out;
        };
        if let Step::Burst(at) = f.step {
            if now.duration_since(at) >= QUIET {
                f.step = Step::Next;
            }
        }
        if matches!(&f.step, Step::Reads(ws) if ws.is_empty()) {
            f.step = Step::Next;
        }
        if let Step::Next = f.step {
            let gaps: Option<Vec<u64>> = f.missing().map(|m| m.take(READS as usize).collect());
            match gaps {
                // To the end, from what came last: what was lost before it is read after.
                None => {
                    let from = f.blocks.keys().next_back().map_or(0, |b| b + 1);
                    self.send(burst_request((from * BLOCK) as u32).in_session(f.session), now, &mut out);
                    f.step = Step::Burst(now);
                }
                Some(gaps) if gaps.is_empty() => {
                    self.terminate(f.session, now, &mut out);
                    let data: Vec<u8> = f.blocks.into_values().flatten().collect();
                    match unpack(&data) {
                        Ok(got) => {
                            self.got_params = Some(got);
                            sh.params = ParamsState::Done;
                        }
                        Err(e) => sh.params = ParamsState::Failed(e),
                    }
                    return out;
                }
                Some(gaps) => {
                    let ask = |b: u64| read_request((b * BLOCK) as u32).in_session(f.session);
                    f.step = Step::Reads(gaps.into_iter().map(|b| self.send(ask(b), now, &mut out)).collect());
                }
            }
        }
        let silent = match &mut f.step {
            Step::Open(w) if w.again_at.is_some() => {
                self.ask_again(w, now, &mut out);
                false
            }
            Step::Open(w) => !w.retry(now, &mut out),
            Step::Reads(ws) => ws.iter_mut().any(|w| !w.retry(now, &mut out)),
            Step::Burst(_) => now.duration_since(f.last_new) >= STALL,
            // (failed already: its reason stands)
            Step::Next | Step::Failed(_) => false,
        };
        if silent {
            f.step = Step::Failed("the vehicle didn't answer over MAVLink FTP".into());
        }
        if let Step::Failed(why) = &f.step {
            self.terminate(f.session, now, &mut out);
            if why.is_empty() && f.opens < OPENS {
                self.open_params(f.opens + 1, now, &mut out);
            } else {
                let why = if why.is_empty() { "the vehicle closed the file" } else { why };
                sh.params = ParamsState::Failed(why.to_string());
            }
            return out;
        }
        let got = f.blocks.values().map(|b| b.len() as u64).sum();
        sh.params = ParamsState::Running { got, about: f.end.unwrap_or(f.about) };
        self.params = Some(f);
        out
    }
}

/// The parameters in a `param.pck`: a header (magic, how many follow, how many there are),
/// then for each its type and flags, how much of its name is the last one's and how much
/// follows, the name, the value, and the default when it is another. Zero bytes before one
/// are padding.
fn unpack(data: &[u8]) -> Result<Vec<VehicleParam>, String> {
    let bad = || "the vehicle's parameter file can't be read".to_string();
    let u16_at = |i: usize| data.get(i..i + 2).map(|b| u16::from_le_bytes([b[0], b[1]])).ok_or_else(bad);
    let defaults = match u16_at(0)? {
        0x671b => false,
        0x671c => true,
        _ => return Err(bad()),
    };
    let count = u16_at(2)? as usize;
    let mut out: Vec<VehicleParam> = Vec::with_capacity(count);
    let mut name: Vec<u8> = Vec::new();
    let mut at = 6;
    loop {
        while data.get(at) == Some(&0) {
            at += 1;
        }
        let Some(head) = data.get(at..at + 2) else { break };
        // AP_Param's type: its size, and the MAV_PARAM_TYPE for it.
        let (size, kind) = match head[0] & 15 {
            1 => (1, 2),
            2 => (2, 4),
            3 => (4, 6),
            4 => (4, 9),
            _ => return Err(bad()),
        };
        let (common, more) = ((head[1] & 15) as usize, (head[1] >> 4) as usize + 1);
        at += 2;
        if common > name.len() {
            return Err(bad());
        }
        name.truncate(common);
        name.extend(data.get(at..at + more).ok_or_else(bad)?);
        at += more;
        let mut value = || {
            let b = data.get(at..at + size).ok_or_else(bad)?;
            at += size;
            Ok::<f64, String>(match kind {
                2 => b[0] as i8 as f64,
                4 => i16::from_le_bytes([b[0], b[1]]) as f64,
                6 => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64,
                _ => f32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64,
            })
        };
        let v = value()?;
        let default = if defaults && head[0] & 16 != 0 { Some(value()?) } else { defaults.then_some(v) };
        out.push(VehicleParam { name: String::from_utf8_lossy(&name).into_owned(), value: v, default, kind });
    }
    if out.len() != count || out.is_empty() {
        // (one enabled meanwhile brings others with it)
        return Err(format!(
            "{} parameters came of {count}: they changed while being read. Download them again.",
            out.len()
        ));
    }
    Ok(out)
}

/// A `param.pck` as the firmware packs one (`pack_param`), for tests here and of the link.
/// `params`: name, AP_Param type, value, default.
#[cfg(test)]
pub(crate) fn pack(params: &[(&str, u8, f64, f64)]) -> Vec<u8> {
    let mut out = 0x671cu16.to_le_bytes().to_vec();
    out.extend([(params.len() as u16).to_le_bytes(), (params.len() as u16).to_le_bytes()].concat());
    let mut last = "";
    for &(name, kind, v, default) in params {
        let bytes = |v: f64| match kind {
            1 => vec![v as i8 as u8],
            2 => (v as i16).to_le_bytes().to_vec(),
            3 => (v as i32).to_le_bytes().to_vec(),
            _ => (v as f32).to_le_bytes().to_vec(),
        };
        let common = name.bytes().zip(last.bytes()).take_while(|(a, b)| a == b).count().min(name.len() - 1);
        let mut p = vec![kind | if v != default { 16 } else { 0 }, (common | (name.len() - common - 1) << 4) as u8];
        p.extend(name[common..].bytes());
        p.extend(bytes(v));
        if v != default {
            p.extend(bytes(default));
        }
        let (size, over) = (bytes(v).len(), (out.len() + p.len()) % BLOCK as usize);
        if over > 0 && over < size {
            out.resize(out.len() + size - over, 0);
        }
        out.extend(p);
        last = name;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::sim::Server;
    use super::*;

    fn many() -> Vec<(String, u8, f64, f64)> {
        (0..900)
            .map(|i| {
                (
                    format!("P{:03}_{}", i / 3, ["ENABLE", "GAIN", "MASK"][i % 3]),
                    [1, 4, 3][i % 3],
                    i as f64 % 100.0 * 0.5,
                    0.0,
                )
            })
            .map(|(n, k, v, d)| (n, k, if k == 4 { v } else { v.trunc() }, d))
            .collect()
    }

    fn server() -> (Server, Vec<(String, u8, f64, f64)>) {
        let p = many();
        let file = pack(&p.iter().map(|(n, k, v, d)| (n.as_str(), *k, *v, *d)).collect::<Vec<_>>());
        (Server::new("@PARAM", vec![("param.pck?withdefaults=1".into(), file, 0)]), p)
    }

    /// Run until the download ends, or for `secs`.
    fn run(e: &mut Engine, sh: &mut Downloads, v: &mut Server, secs: f64) {
        let t0 = Instant::now();
        let end = v.secs() + secs;
        while sh.params.active() && v.secs() < end {
            let now = t0 + Duration::from_secs_f64(v.secs());
            for r in e.step_params(sh, now) {
                v.handle(&r.0);
            }
            let now = t0 + Duration::from_secs_f64(v.secs() + v.tick_ms / 1000.0);
            for p in v.tick() {
                e.on_frame(&p, now);
            }
        }
    }

    #[test]
    fn packed_parameters_read_back() {
        let list = [
            ("ACRO_BAL_PITCH", 4, 1.5, 1.0),
            ("ACRO_BAL_ROLL", 4, 1.0, 1.0),
            ("EK3_GPS_CHECK", 1, -97.0, 31.0),
            ("LOG_BITMASK", 3, 180222.0, 176126.0),
            ("RC1_MAX", 2, 2000.0, 1900.0),
        ];
        let got = unpack(&pack(&list)).unwrap();
        let back: Vec<_> = got.iter().map(|p| (p.name.as_str(), p.value, p.default)).collect();
        assert_eq!(back, list.map(|(n, _, v, d)| (n, v, Some(d))));
        let mut short = pack(&list);
        short[2] = 6;
        assert!(unpack(&short).unwrap_err().contains("5 parameters came of 6"));
        for bad in [&b""[..], b"\x1c\x67", b"\x00\x00\x01\x00\x01\x00", &pack(&list)[..40]] {
            assert!(unpack(bad).is_err());
        }
    }

    /// All of them, exactly, over links that lose some of both ways.
    #[test]
    fn parameters_come_over_a_lossy_link() {
        for loss in [0.0, 0.05, 0.25] {
            let (mut v, want) = server();
            (v.loss, v.latency_ms, v.rate) = (loss, 40.0, 400.0);
            let (mut e, mut sh) = (Engine::default(), Downloads { armed: true, ..Default::default() });
            sh.params = ParamsState::Wanted;
            run(&mut e, &mut sh, &mut v, 120.0);
            assert_eq!(sh.params, ParamsState::Done, "loss {loss}");
            let got = e.got_params.take().unwrap();
            let got: Vec<_> = got.iter().map(|p| (p.name.clone(), p.value, p.default)).collect();
            assert_eq!(got, want.into_iter().map(|(n, _, v, d)| (n, v, Some(d))).collect::<Vec<_>>());
            assert!(e.params.is_none());
        }
    }

    /// Why it failed is kept, however long the link was quiet before: a vehicle busy with
    /// another transfer is asked for longer than a stall, and a file it closed is opened again.
    #[test]
    fn a_quiet_link_keeps_the_reason() {
        let (mut v, _) = server();
        let (mut e, mut sh) = (Engine::default(), Downloads { params: ParamsState::Wanted, ..Default::default() });
        while sh.params.active() && v.secs() < 120.0 {
            v.hold(0);
            run(&mut e, &mut sh, &mut v, 0.5);
        }
        assert_eq!(sh.params, ParamsState::Failed(BUSY.into()), "after {:.0} s", v.secs());

        let (mut v, _) = server();
        v.rate = 50.0;
        let (mut e, mut sh) = (Engine::default(), Downloads { params: ParamsState::Wanted, ..Default::default() });
        run(&mut e, &mut sh, &mut v, 1.0);
        let f = e.params.as_mut().unwrap();
        assert!(matches!(f.step, Step::Burst(_)) && f.opens == 1);
        let late = f.last_new + STALL + Duration::from_secs(1);
        let closed = Packet { session: f.session, opcode: op::NAK, req_opcode: op::BURST, ..Default::default() };
        e.on_frame(&Packet { data: vec![err::INVALID_SESSION], ..closed }, late);
        e.step_params(&mut sh, late);
        assert!(sh.params.active(), "{:?}", sh.params);
        assert_eq!(e.params.as_ref().unwrap().opens, 2, "opened again");
    }

    #[test]
    fn it_waits_its_turn_stops_and_fails_plainly() {
        let (mut v, _) = server();
        v.rate = 50.0;
        let (mut e, mut sh) = (Engine::default(), Downloads { want_list: true, ..Default::default() });
        sh.params = ParamsState::Wanted;
        assert!(!e.params_turn(&sh), "the logs' listing first");
        sh.want_list = false;
        assert!(e.params_turn(&sh));
        run(&mut e, &mut sh, &mut v, 1.0);
        assert!(matches!(sh.params, ParamsState::Running { got, about } if got > 0 && about > got), "{:?}", sh.params);
        sh.params = ParamsState::Idle;
        let out = e.step_params(&mut sh, Instant::now());
        assert_eq!(out.len(), 1, "its file closed");
        assert_eq!(out[0].0.opcode, op::TERMINATE);
        assert!(!e.params_turn(&sh));

        // No such file (not ArduPilot, or built without it); and no answer at all.
        for (silent, why) in [(false, "doesn't offer"), (true, "didn't answer")] {
            let mut v = Server::new("/APM/LOGS", Vec::new());
            v.loss = if silent { 1.0 } else { 0.0 };
            let (mut e, mut sh) = (Engine::default(), Downloads::default());
            sh.params = ParamsState::Wanted;
            run(&mut e, &mut sh, &mut v, 120.0);
            assert!(matches!(&sh.params, ParamsState::Failed(e) if e.contains(why)), "{:?}", sh.params);
        }
    }
}
