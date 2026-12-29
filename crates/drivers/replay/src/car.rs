//! The recorded car: what each module answered, and where replay is in it.

use crate::format::{Exchange, Failure, Link, Record, Recording, Transport};
use opentune_core::{Capabilities, ConnectConfig, EcuId, Error, MemoryRegion, Result, TimedFrame};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Arc;

/// [`Recorded`] with its error turned back into the original one.
type Timed<T> = (Result<T>, u64);

/// One recorded result and how long it took, µs.
type Recorded<T> = (std::result::Result<T, Failure>, u64);

/// A request, how the dynamic identifiers in it were defined, and the session.
type Asked = (Vec<u8>, Vec<u8>, Option<u8>);

/// What a module's answers can depend on besides the request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
struct State {
    /// The diagnostic session last entered on this connection.
    session: u8,
    /// Dynamic identifiers: each with the requests that defined it.
    dynamic: BTreeMap<u16, Vec<u8>>,
}

impl State {
    /// Follow a request that got `answer`.
    fn after(&mut self, req: &[u8], answer: &[u8]) {
        match (req, answer) {
            ([0x10, s, ..], [0x50, ..]) => self.session = s & 0x7F,
            ([0x2C, 0x03], [0x6C, ..]) => self.dynamic.clear(),
            ([0x2C, 0x03, h, l], [0x6C, ..]) => {
                self.dynamic.remove(&u16::from_be_bytes([*h, *l]));
            }
            ([0x2C, 0x01 | 0x02, h, l, ..], [0x6C, ..]) => {
                let id = u16::from_be_bytes([*h, *l]);
                self.dynamic.entry(id).or_default().extend(&req[1..]);
            }
            _ => {}
        }
    }

    /// How the dynamic identifiers `req` reads are defined (empty: it reads
    /// none).
    fn defines(&self, req: &[u8]) -> Vec<u8> {
        let [0x22, dids @ ..] = req else {
            return Vec::new();
        };
        dids.chunks_exact(2)
            .filter_map(|d| self.dynamic.get(&u16::from_be_bytes([d[0], d[1]])))
            .flatten()
            .copied()
            .collect()
    }
}

/// One time a request was recorded.
struct Seen {
    session: u8,
    defined: Vec<u8>,
    x: Exchange,
}

/// Values given out in turn, over and over.
struct Turns<T> {
    all: Vec<T>,
    next: usize,
}

impl<T> Default for Turns<T> {
    fn default() -> Self {
        Self {
            all: Vec::new(),
            next: 0,
        }
    }
}

impl<T> Turns<T> {
    fn next(&mut self) -> Option<&T> {
        let v = self.all.get(self.next % self.all.len().max(1))?;
        self.next += 1;
        Some(v)
    }
}

struct Module {
    link: Link,
    opens: Vec<(u64, Option<Failure>)>,
    opened: usize,
    requests: HashMap<Vec<u8>, Vec<Seen>>,
    /// Answers given so far, per request and what it depended on.
    given: HashMap<Asked, usize>,
    ids: Turns<Recorded<EcuId>>,
    memory: HashMap<(u32, u32), Turns<Recorded<Vec<u8>>>>,
    kline: HashMap<Vec<u8>, Turns<(Vec<u8>, u64)>>,
    echo: bool,
    now: State,
}

impl Module {
    fn new(link: Link) -> Self {
        Self {
            link,
            opens: Vec::new(),
            opened: 0,
            requests: HashMap::new(),
            given: HashMap::new(),
            ids: Turns::default(),
            memory: HashMap::new(),
            kline: HashMap::new(),
            echo: true,
            now: State::default(),
        }
    }
}

/// See the module docs.
pub(crate) struct Car {
    /// File name and what was recorded with.
    pub title: String,
    pub caps: Capabilities,
    pub frames: Arc<Vec<TimedFrame>>,
    modules: Vec<Module>,
    volts: Turns<std::result::Result<Option<u32>, Failure>>,
}

fn hex(b: &[u8]) -> String {
    let shown = &b[..b.len().min(24)];
    let mut s: Vec<String> = shown.iter().map(|x| format!("{x:02X}")).collect();
    if shown.len() < b.len() {
        s.push(format!("… ({} bytes)", b.len()));
    }
    s.join(" ")
}

fn missing(what: String) -> Error {
    crate::note_missing(&what);
    Error::NotRecorded(what)
}

impl Car {
    pub fn new(rec: &Recording, path: &Path) -> Self {
        let mut modules: Vec<Module> = Vec::new();
        // The module and state of each recorded connection.
        let mut conns: HashMap<(usize, u32), (usize, State)> = HashMap::new();
        let mut volts = Vec::new();
        let mut frames: Vec<TimedFrame> = Vec::new();
        let (mut capture, mut base) = (None, 0);
        let mut drivers: Vec<&str> = Vec::new();
        let mut caps = Capabilities::default();
        for (run, r) in rec.records() {
            match r {
                Record::Open(o) => {
                    let i = modules
                        .iter()
                        .position(|m| m.link == o.link)
                        .unwrap_or_else(|| {
                            modules.push(Module::new(o.link.clone()));
                            modules.len() - 1
                        });
                    if !o.mid {
                        modules[i].opens.push((o.d, o.e.clone()));
                    }
                    conns.insert((run, o.c), (i, State::default()));
                    match o.link.via {
                        Transport::IsoTp => caps.can = true,
                        Transport::Tp20 => (caps.can, caps.vwtp20) = (true, true),
                        Transport::KLine => caps.kline = true,
                        Transport::DoIp => caps.doip = true,
                    }
                    if !drivers.contains(&o.drv.as_str()) {
                        drivers.push(&o.drv);
                    }
                }
                Record::X(x) => {
                    let Some((i, state)) = conns.get_mut(&(run, x.c)) else {
                        continue;
                    };
                    let seen = Seen {
                        session: state.session,
                        defined: state.defines(&x.q),
                        x: (**x).clone(),
                    };
                    state.after(&x.q, &x.a);
                    let all = modules[*i].requests.entry(x.q.clone()).or_default();
                    all.push(seen);
                }
                Record::Id { c, id, e, d, .. } => {
                    if let Some((i, _)) = conns.get(&(run, *c)) {
                        let r = match (id, e) {
                            (Some(id), None) => Ok((**id).clone()),
                            (_, Some(e)) => Err(e.clone()),
                            (None, None) => continue,
                        };
                        modules[*i].ids.all.push((r, *d));
                    }
                }
                Record::Mem {
                    c,
                    addr,
                    len,
                    a,
                    e,
                    d,
                    ..
                } => {
                    if let Some((i, _)) = conns.get(&(run, *c)) {
                        let r = e.clone().map_or_else(|| Ok(a.clone()), Err);
                        let all = modules[*i].memory.entry((*addr, *len)).or_default();
                        all.all.push((r, *d));
                        caps.read_memory = true;
                    }
                }
                Record::Kline {
                    c, w, r, echo, d, ..
                } => {
                    if let Some((i, _)) = conns.get(&(run, *c)) {
                        let m = &mut modules[*i];
                        m.echo = *echo;
                        let all = m.kline.entry(w.clone()).or_default();
                        all.all.push((r.clone(), *d));
                        caps.kline = true;
                    }
                }
                Record::Volt { mv, e, .. } => {
                    volts.push(e.clone().map_or(Ok(*mv), Err));
                    caps.battery_voltage = true;
                }
                Record::Mon { drv, .. } => {
                    caps.can = true;
                    if !drivers.contains(&drv.as_str()) {
                        drivers.push(drv);
                    }
                }
                Record::F(f) => {
                    if capture != Some((run, f.c)) {
                        capture = Some((run, f.c));
                        // Captures follow each other a second apart.
                        base = frames.last().map_or(0, |l| l.ts_us + 1_000_000);
                    }
                    let mut t = TimedFrame::classic(base + f.t, f.i, f.x, f.d.clone());
                    t.rtr = f.r;
                    t.frame.fd = f.fd > 0;
                    t.frame.brs = f.fd == 2;
                    frames.push(t);
                }
                Record::Close { .. }
                | Record::Late { .. }
                | Record::Gap { .. }
                | Record::End { .. }
                | Record::Unknown => {}
            }
        }
        let file = path.file_name().unwrap_or_default().to_string_lossy();
        Self {
            title: match drivers.as_slice() {
                [] => file.into_owned(),
                d => format!("{file}, recorded with {}", d.join(", ")),
            },
            caps,
            frames: Arc::new(frames),
            modules,
            volts: Turns {
                all: volts,
                next: 0,
            },
        }
    }

    /// Bind to the module `cfg` addresses: its number, how long opening took
    /// and why it failed. A module that is not in the recording opens too (a
    /// real adapter opens without asking the module); its requests fail.
    pub fn open(&mut self, cfg: &ConnectConfig) -> (usize, u64, Option<Error>) {
        let i = match self.modules.iter().position(|m| m.link.serves(cfg)) {
            Some(i) => i,
            None => {
                let link = Link::of(cfg, &Capabilities::default());
                self.modules.push(Module::new(link));
                self.modules.len() - 1
            }
        };
        let m = &mut self.modules[i];
        m.now = State::default();
        // In recorded order; after the last one, its outcome stays.
        let last = m.opens.len().saturating_sub(1);
        let (d, e) = m.opens.get(m.opened.min(last)).cloned().unwrap_or_default();
        m.opened += 1;
        (i, d, e.map(|e| e.to_error()))
    }

    /// Start over: every request gets its first recorded answer again.
    pub fn rewind(&mut self) {
        self.volts.next = 0;
        for m in &mut self.modules {
            (m.opened, m.ids.next) = (0, 0);
            m.given.clear();
            m.memory.values_mut().for_each(|t| t.next = 0);
            m.kline.values_mut().for_each(|t| t.next = 0);
        }
    }

    fn not_recorded(&self, i: usize, what: &str) -> Error {
        let m = &self.modules[i];
        let known = |m: &Module| {
            !(m.requests.is_empty()
                && m.ids.all.is_empty()
                && m.memory.is_empty()
                && m.kline.is_empty())
        };
        if known(m) {
            return missing(format!("{what} to {}", m.link));
        }
        let others: Vec<String> = self
            .modules
            .iter()
            .filter(|m| known(m))
            .map(|m| m.link.to_string())
            .collect();
        missing(format!(
            "{what} to {}: nothing was recorded there (recorded: {})",
            m.link,
            if others.is_empty() {
                "no module".to_string()
            } else {
                others.join(", ")
            }
        ))
    }

    /// The next recorded answer to `req`. The outer error: there is none.
    pub fn answer(&mut self, i: usize, req: &[u8], once: bool) -> Result<Timed<Vec<u8>>> {
        let m = &mut self.modules[i];
        let defined = m.now.defines(req);
        let seen: Vec<&Seen> = m
            .requests
            .get(req)
            .map(|v| v.iter().filter(|s| s.defined == defined).collect())
            .unwrap_or_default();
        // A module can answer differently in another diagnostic session:
        // prefer the answers given in this one.
        let session = m.now.session;
        let same: Vec<&Seen> = seen
            .iter()
            .filter(|s| s.session == session)
            .copied()
            .collect();
        let (seen, key) = if same.is_empty() {
            (seen, None)
        } else {
            (same, Some(session))
        };
        if seen.is_empty() {
            return Err(self.not_recorded(i, &format!("the request {}", hex(req))));
        }
        let given = m.given.entry((req.to_vec(), defined, key)).or_default();
        if once && *given >= seen.len() {
            let what = format!("the request {} more than {} time(s)", hex(req), seen.len());
            return Err(self.not_recorded(i, &what));
        }
        let x = &seen[*given % seen.len()].x;
        *given += 1;
        let r = match &x.e {
            Some(e) => Err(e.to_error()),
            None => Ok(x.a.clone()),
        };
        let d = x.d;
        if let Ok(a) = &r {
            m.now.after(req, a);
        }
        Ok((r, d))
    }

    pub fn voltage(&mut self) -> Result<Option<u32>> {
        match self.volts.next() {
            Some(Ok(v)) => Ok(*v),
            Some(Err(e)) => Err(e.to_error()),
            None => Ok(None),
        }
    }

    pub fn ecu_id(&mut self, i: usize) -> Result<Timed<EcuId>> {
        if let Some((r, d)) = self.modules[i].ids.next() {
            return Ok((r.clone().map_err(|e| e.to_error()), *d));
        }
        Err(self.not_recorded(i, "the adapter's own identity read"))
    }

    pub fn memory(&mut self, i: usize, region: MemoryRegion) -> Result<Timed<Vec<u8>>> {
        let key = (region.address, region.length);
        if let Some((r, d)) = self.modules[i].memory.get_mut(&key).and_then(Turns::next) {
            return Ok((r.clone().map_err(|e| e.to_error()), *d));
        }
        let what = format!(
            "a block read of {} bytes at 0x{:X}",
            region.length, region.address
        );
        Err(self.not_recorded(i, &what))
    }

    pub fn kline(&mut self, i: usize, w: &[u8], once: bool) -> Result<(Vec<u8>, u64)> {
        if let Some(t) = self.modules[i].kline.get_mut(w) {
            if !once || t.next < t.all.len() {
                if let Some(r) = t.next() {
                    return Ok(r.clone());
                }
            }
        }
        Err(self.not_recorded(i, &format!("the K-line request {}", hex(w))))
    }

    pub fn echoes(&self, i: usize) -> bool {
        self.modules[i].echo
    }
}
