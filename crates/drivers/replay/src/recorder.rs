//! Recording: a [`Recorder`] writes the file, a [`RecordingInterface`] around
//! any driver feeds it.
//!
//! The driver's thread only formats a line and hands it to a writer thread, so
//! a slow disk cannot hold up the bus. When that thread falls far behind,
//! records are dropped and a gap says how many. A write error (a full disk)
//! ends the recording with a message; the connection to the car carries on.

use crate::format::{Exchange, Failure, Frame, Header, Line, Link, Open, Record, VERSION};
use opentune_core::protocol::kline::KLineRaw;
use opentune_core::protocol::seedkey::SeedKey;
use opentune_core::protocol::DiagTransport;
use opentune_core::redact::{redact, RedactContext};
use opentune_core::{
    CanMonitor, Capabilities, ConnectConfig, EcuId, Error, Interface, InterfaceInfo, ListenOnly,
    MemoryRegion, MonitorOpts, Progress, Registry, Result, TimedFrame, REPLAY_DRIVER,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// What an app must tell the user when recording starts.
pub const PRIVACY_NOTE: &str = "This recording is private: it can hold the car's VIN and serial \
     numbers. Security-access exchanges are left out. Before you share it, run \
     `opentune recording sanitize`.";

/// Lines waiting for the disk before new ones are dropped.
const QUEUE: usize = 65_536;
/// How often what was written is pushed to the disk itself.
const SYNC_EVERY: Duration = Duration::from_secs(5);
/// Longer requests are flash or bulk data: only their length is noted.
const MAX_REQUEST: usize = 256;
/// Longer block reads belong in an image file, not in a recording.
const MAX_BLOCK: usize = 4096;
/// Connection settings worth recording. The port, file names and anything
/// unknown stay out.
const KEEP_OPTIONS: &[&str] = &[
    "transport",
    "tp20_addr",
    "tp20_rx_id",
    "bus",
    "bitrate",
    "layer",
    "init",
];

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Where a recording goes: a file, or anything in tests.
pub trait Sink: Write + Send {
    /// Push what was written to the storage itself.
    fn sync(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Sink for std::fs::File {
    fn sync(&mut self) -> std::io::Result<()> {
        self.sync_data()
    }
}

/// How a recording is doing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    /// The file.
    pub path: PathBuf,
    /// Requests written.
    pub exchanges: u64,
    /// CAN frames written.
    pub frames: u64,
    /// Bytes written.
    pub bytes: u64,
    /// Records dropped because the disk was too slow.
    pub dropped: u64,
    /// Why recording stopped by itself.
    pub error: Option<String>,
}

#[derive(Default)]
struct Shared {
    exchanges: AtomicU64,
    frames: AtomicU64,
    bytes: AtomicU64,
    dropped: AtomicU64,
    error: Mutex<Option<String>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Exchange,
    Frame,
    Other,
}

struct Inner {
    id: u64,
    path: PathBuf,
    t0: Instant,
    conns: AtomicU32,
    /// Dropped records not yet noted in the file.
    unnoted: AtomicU64,
    tx: Mutex<Option<SyncSender<(Kind, String)>>>,
    worker: Mutex<Option<JoinHandle<()>>>,
    shared: Arc<Shared>,
}

/// A running recording. Clones share it.
#[derive(Clone)]
pub struct Recorder(Arc<Inner>);

/// Called once, from the writer thread, when a recording stops by itself.
pub type OnError = Box<dyn Fn(&str) + Send>;

impl Recorder {
    /// Record to `path`. An existing recording is continued; any other
    /// existing file is refused, and so is a sanitized recording.
    pub fn start(path: &Path, app: &str, on_error: Option<OnError>) -> std::io::Result<Self> {
        let bad = |m: String| std::io::Error::new(std::io::ErrorKind::InvalidInput, m);
        let mut opts = std::fs::OpenOptions::new();
        opts.read(true).append(true).create(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(path)?;
        if f.metadata()?.len() > 0 {
            let h = crate::format::read_header(path)
                .map_err(|e| bad(format!("{e}; recording never overwrites another file")))?;
            if h.sanitized {
                return Err(bad(format!(
                    "{} has been sanitized; record to a new file",
                    path.display()
                )));
            }
            // A run that was cut off left half a line: end it.
            f.seek(SeekFrom::End(-1))?;
            let mut last = [0u8];
            f.read_exact(&mut last)?;
            if last != *b"\n" {
                f.write_all(b"\n")?;
            }
        }
        Self::to_sink(Box::new(f), path, app, on_error)
    }

    /// Record to `sink`; `path` is only shown.
    pub fn to_sink(
        mut sink: Box<dyn Sink>,
        path: &Path,
        app: &str,
        on_error: Option<OnError>,
    ) -> std::io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let header = Line::Header(Header {
            opentune_recording: VERSION,
            app: app.into(),
            started_unix_ms: opentune_core::monitor::unix_us(std::time::SystemTime::now()) / 1000,
            ..Header::default()
        });
        // Written here, so a file that cannot be written fails at once.
        sink.write_all(format!("{}\n", header.to_text()).as_bytes())?;
        let (tx, rx) = sync_channel(QUEUE);
        let shared = Arc::new(Shared::default());
        let (sh, shown) = (shared.clone(), path.to_path_buf());
        let worker = std::thread::Builder::new()
            .name("opentune-recorder".into())
            .spawn(move || {
                if let Err(e) = write_loop(sink.as_mut(), &rx, &sh) {
                    let msg = stop_message(&e, &shown);
                    *lock(&sh.error) = Some(msg.clone());
                    if let Some(f) = on_error {
                        f(&msg);
                    }
                }
            })?;
        Ok(Self(Arc::new(Inner {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            path: path.to_path_buf(),
            t0: Instant::now(),
            conns: AtomicU32::new(1),
            unnoted: AtomicU64::new(0),
            tx: Mutex::new(Some(tx)),
            worker: Mutex::new(Some(worker)),
            shared,
        })))
    }

    fn now(&self) -> u64 {
        u64::try_from(self.0.t0.elapsed().as_micros()).unwrap_or(u64::MAX)
    }

    fn push(&self, r: Record) {
        let kind = match &r {
            Record::X(_) => Kind::Exchange,
            Record::F(_) => Kind::Frame,
            _ => Kind::Other,
        };
        let g = lock(&self.0.tx);
        let Some(tx) = g.as_ref() else { return };
        let missed = self.0.unnoted.load(Ordering::Relaxed);
        if missed > 0 {
            let gap = Line::Record(Record::Gap {
                t: self.now(),
                c: 0,
                why: format!("{missed} records dropped: the disk was too slow"),
            });
            if tx.try_send((Kind::Other, gap.to_text())).is_ok() {
                self.0.unnoted.store(0, Ordering::Relaxed);
            }
        }
        // `Disconnected`: the writer stopped with an error, already reported.
        if let Err(TrySendError::Full(_)) = tx.try_send((kind, Line::Record(r).to_text())) {
            self.0.unnoted.fetch_add(1, Ordering::Relaxed);
            self.0.shared.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// How it is doing.
    pub fn status(&self) -> Status {
        let s = &self.0.shared;
        Status {
            path: self.0.path.clone(),
            exchanges: s.exchanges.load(Ordering::Relaxed),
            frames: s.frames.load(Ordering::Relaxed),
            bytes: s.bytes.load(Ordering::Relaxed),
            dropped: s.dropped.load(Ordering::Relaxed),
            error: lock(&s.error).clone(),
        }
    }

    /// Stop, wait until everything is on the disk, and report.
    pub fn finish(&self) -> Status {
        self.0.close();
        self.status()
    }
}

impl Inner {
    fn close(&self) {
        let Some(tx) = lock(&self.tx).take() else {
            return;
        };
        let t = u64::try_from(self.t0.elapsed().as_micros()).unwrap_or(u64::MAX);
        let end = Line::Record(Record::End { t });
        // Blocks while the queue is full; fails when the writer has stopped.
        let _ = tx.send((Kind::Other, end.to_text()));
        drop(tx);
        if let Some(w) = lock(&self.worker).take() {
            let _ = w.join();
        }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.close();
    }
}

fn write_loop(
    sink: &mut dyn Sink,
    rx: &Receiver<(Kind, String)>,
    sh: &Shared,
) -> std::io::Result<()> {
    let mut synced = Instant::now();
    let mut dirty = true;
    let mut buf = Vec::new();
    loop {
        let first = match rx.recv_timeout(SYNC_EVERY) {
            Ok(m) => Some(m),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        buf.clear();
        let (mut exchanges, mut frames) = (0, 0);
        let mut next = first;
        while let Some((kind, line)) = next {
            buf.extend_from_slice(line.as_bytes());
            buf.push(b'\n');
            match kind {
                Kind::Exchange => exchanges += 1,
                Kind::Frame => frames += 1,
                Kind::Other => {}
            }
            next = (buf.len() < 256 * 1024)
                .then(|| rx.try_recv().ok())
                .flatten();
        }
        if !buf.is_empty() {
            sink.write_all(&buf)?;
            dirty = true;
            sh.exchanges.fetch_add(exchanges, Ordering::Relaxed);
            sh.frames.fetch_add(frames, Ordering::Relaxed);
            sh.bytes.fetch_add(buf.len() as u64, Ordering::Relaxed);
        }
        if dirty && synced.elapsed() >= SYNC_EVERY {
            sink.sync()?;
            synced = Instant::now();
            dirty = false;
        }
    }
    sink.flush()?;
    sink.sync()
}

/// ENOSPC / EDQUOT, and Windows' ERROR_HANDLE_DISK_FULL / ERROR_DISK_FULL.
fn is_disk_full(e: &std::io::Error) -> bool {
    let full: &[i32] = if cfg!(windows) {
        &[39, 112]
    } else if cfg!(target_os = "macos") {
        &[28, 69]
    } else {
        &[28, 122]
    };
    e.raw_os_error().is_some_and(|c| full.contains(&c))
}

fn stop_message(e: &std::io::Error, path: &Path) -> String {
    let why = if is_disk_full(e) {
        "the disk is full".to_string()
    } else {
        format!("the file could not be written ({e})")
    };
    format!(
        "Recording stopped: {why}. {} keeps what was recorded up to now, and the connection to \
         the car is not affected.",
        path.display()
    )
}

/// The place an app keeps its running [`Recorder`]. Every wrapped driver looks
/// here at each request, so recording can start and stop under an open
/// connection.
#[derive(Clone, Default)]
pub struct Slot(Arc<Mutex<Option<Recorder>>>);

impl Slot {
    /// An empty slot.
    pub fn new() -> Self {
        Self::default()
    }

    /// Start recording to `r`; returns the recorder it replaces.
    pub fn set(&self, r: Recorder) -> Option<Recorder> {
        lock(&self.0).replace(r)
    }

    /// Stop recording. The caller finishes the recorder.
    pub fn take(&self) -> Option<Recorder> {
        lock(&self.0).take()
    }

    /// The running recorder.
    pub fn get(&self) -> Option<Recorder> {
        lock(&self.0).clone()
    }

    /// Wrap one driver.
    pub fn wrap(&self, drv: Box<dyn Interface>) -> Box<dyn Interface> {
        Box::new(RecordingInterface::new(drv, self.clone()))
    }

    /// Wrap every driver `reg` makes, except `replay`: a recording of a
    /// recording would look like another visit to the car.
    pub fn attach(&self, reg: &mut Registry) {
        let slot = self.clone();
        reg.set_wrap(Box::new(move |d| {
            if d.info().id == REPLAY_DRIVER {
                d
            } else {
                slot.wrap(d)
            }
        }));
    }
}

/// Security-access requests: SecurityAccess, Authentication and
/// SecuredDataTransmission.
fn is_security_request(sid: u8) -> bool {
    matches!(sid, 0x27 | 0x29 | 0x84)
}

/// The same for the first bytes of any message, request or answer.
fn is_security_message(m: &[u8]) -> bool {
    match m {
        [0x7F, sid, ..] => is_security_request(*sid),
        [sid, ..] => is_security_request(*sid) || matches!(sid, 0x67 | 0x69 | 0xC4),
        [] => false,
    }
}

/// Finds another tester's security-access messages in a bus capture, so their
/// frames can be left out too. It follows ISO-TP on the diagnostic ids and VW
/// TP2.0 channels whose setup it has seen.
#[derive(Default)]
struct FrameGuard {
    /// Bytes still to come of a message being left out, per id.
    hiding: HashMap<(u32, bool), usize>,
    /// Ids of open TP2.0 channels, with the bytes left of the message running.
    tp20: HashMap<u32, usize>,
}

impl FrameGuard {
    fn hides(&mut self, f: &TimedFrame) -> bool {
        let (id, d) = (f.id(), f.data());
        if !f.extended && (0x200..0x300).contains(&id) {
            // `<dst> D0 <rx lo> <rx hi> <tx lo> <tx hi> <app>`: channel set up.
            if let [_, 0xD0, a, b, c, e, ..] = d {
                for (lo, hi) in [(*a, *b), (*c, *e)] {
                    let id = u32::from(lo) | u32::from(hi & 0x07) << 8;
                    self.tp20.insert(id, 0);
                }
            }
            return false;
        }
        if !f.extended && self.tp20.contains_key(&id) {
            return self.hides_tp20(id, d);
        }
        let diagnostic = if f.extended {
            matches!(id >> 16, 0x18DA | 0x18DB)
        } else {
            (0x600..0x800).contains(&id)
        };
        if !diagnostic {
            return false;
        }
        // BMW puts the target address before the ISO-TP bytes.
        let bmw = id == 0x6F1 || ((0x600..0x700).contains(&id) && d.first() == Some(&0xF1));
        let d = if bmw { d.get(1..).unwrap_or(&[]) } else { d };
        let key = (id, f.extended);
        let Some(&pci) = d.first() else { return false };
        match pci >> 4 {
            // Single frame; a CAN FD one has its length in the second byte.
            0 => {
                self.hiding.remove(&key);
                is_security_message(d.get(if pci == 0 { 2 } else { 1 }..).unwrap_or(&[]))
            }
            1 => {
                self.hiding.remove(&key);
                let msg = d.get(2..).unwrap_or(&[]);
                let hide = is_security_message(msg);
                if hide {
                    let len =
                        usize::from(pci & 15) << 8 | usize::from(d.get(1).copied().unwrap_or(0));
                    self.hiding.insert(key, len.saturating_sub(msg.len()));
                }
                hide
            }
            2 => match self.hiding.get_mut(&key) {
                Some(left) => {
                    *left = left.saturating_sub(d.len() - 1);
                    if *left == 0 {
                        self.hiding.remove(&key);
                    }
                    true
                }
                None => false,
            },
            _ => false,
        }
    }

    fn hides_tp20(&mut self, id: u32, d: &[u8]) -> bool {
        let Some(&op) = d.first() else { return false };
        if op >> 4 > 3 {
            return false; // ACK, parameters, disconnect
        }
        let key = (id, false);
        let left = self.tp20.get(&id).copied().unwrap_or(0);
        if left > 0 {
            self.tp20.insert(id, left.saturating_sub(d.len() - 1));
            return self.hiding.contains_key(&key);
        }
        // The first frame of a message: length (2 bytes), then the service.
        let (Some(len), Some(msg)) = (d.get(1..3), d.get(3..)) else {
            return false;
        };
        let len = usize::from(len[0] & 0x7F) << 8 | usize::from(len[1]);
        self.tp20.insert(id, len.saturating_sub(msg.len()));
        let hide = is_security_message(msg);
        if hide {
            self.hiding.insert(key, 0);
        } else {
            self.hiding.remove(&key);
        }
        hide
    }
}

/// A K-line burst whose answer is still coming in.
struct Burst {
    rec: Recorder,
    t: u64,
    c: u32,
    w: Vec<u8>,
    r: Vec<u8>,
    d: u64,
    echo: bool,
}

/// Whether `b` starts with a Subaru SSM2 packet that only reads.
pub(crate) fn is_ssm_read(b: &[u8]) -> bool {
    matches!(b, [0x80, _, _, len, 0xA0 | 0xA8 | 0xBF, ..] if usize::from(*len) + 5 == b.len())
}

/// A driver whose traffic is recorded while its [`Slot`] holds a recorder.
/// Everything is passed through unchanged.
pub struct RecordingInterface {
    /// In a cell because the trait's `&self` calls need the inner monitor.
    inner: RefCell<Box<dyn Interface>>,
    slot: Slot,
    /// What [`Interface::open`] opened: the first record of a connection.
    open: Option<Open>,
    /// Connection number in the recorder with this id.
    conn: Option<(u64, u32)>,
    redact: RedactContext,
    burst: Option<Burst>,
    echoes: bool,
    max_write: Option<usize>,
    guard: FrameGuard,
    /// Frames the adapter had dropped when it was last noted.
    mon_dropped: u64,
}

impl RecordingInterface {
    /// Wrap `inner`.
    pub fn new(inner: Box<dyn Interface>, slot: Slot) -> Self {
        Self {
            inner: RefCell::new(inner),
            slot,
            open: None,
            conn: None,
            redact: RedactContext::default(),
            burst: None,
            echoes: true,
            max_write: None,
            guard: FrameGuard::default(),
            mon_dropped: 0,
        }
    }

    fn failure(&self, e: &Error) -> Failure {
        Failure::of(e, |m| redact(m, &self.redact))
    }

    /// The recorder and this connection's number, writing the `open` record
    /// first when the recorder has not seen the connection.
    fn active(&mut self) -> Option<(Recorder, u32)> {
        let rec = self.slot.get()?;
        if let Some((id, c)) = self.conn {
            if id == rec.0.id {
                return Some((rec, c));
            }
        }
        let c = rec.0.conns.fetch_add(1, Ordering::Relaxed);
        self.conn = Some((rec.0.id, c));
        if let Some(o) = &self.open {
            rec.push(Record::Open(Box::new(Open {
                t: rec.now(),
                c,
                mid: true,
                d: 0,
                ..o.clone()
            })));
        }
        Some((rec, c))
    }

    fn end_burst(&mut self) {
        let Some(b) = self.burst.take() else { return };
        b.rec.push(if is_ssm_read(&b.w) {
            Record::Kline {
                t: b.t,
                c: b.c,
                w: b.w,
                r: b.r,
                echo: b.echo,
                d: b.d,
            }
        } else {
            Record::Gap {
                t: b.t,
                c: b.c,
                why: format!(
                    "raw K-line bytes that are not a Subaru SSM read ({} written, {} read)",
                    b.w.len(),
                    b.r.len()
                ),
            }
        });
    }

    fn with_mon<R>(&self, f: impl FnOnce(&mut dyn CanMonitor) -> R) -> Option<R> {
        self.inner.borrow_mut().can_monitor().map(f)
    }
}

fn no_transport() -> Error {
    Error::Unsupported("the driver no longer exposes this transport".into())
}

fn elapsed_us(rec: &Recorder, t: u64) -> u64 {
    rec.now().saturating_sub(t)
}

impl Interface for RecordingInterface {
    fn info(&self) -> InterfaceInfo {
        self.inner.borrow().info()
    }

    fn capabilities(&self) -> Capabilities {
        self.inner.borrow().capabilities()
    }

    fn open(&mut self, cfg: &ConnectConfig) -> Result<()> {
        self.end_burst();
        self.conn = None;
        self.open = None;
        // A port name can end in the adapter's serial number.
        self.redact.secrets = cfg.options.get("port").cloned().into_iter().collect();
        let started = Instant::now();
        let r = self.inner.get_mut().open(cfg);
        let d = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
        let info = self.inner.get_mut().info();
        let caps = self.inner.get_mut().capabilities();
        let open = Open {
            t: 0,
            c: 0,
            drv: info.id,
            name: info.display_name,
            fw: info.firmware.unwrap_or_default(),
            link: Link::of(cfg, &caps),
            opts: cfg
                .options
                .iter()
                .filter(|(k, _)| KEEP_OPTIONS.contains(&k.as_str()))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            d,
            e: r.as_ref().err().map(|e| self.failure(e)),
            mid: false,
        };
        if let Some(rec) = self.slot.get() {
            let c = rec.0.conns.fetch_add(1, Ordering::Relaxed);
            self.conn = Some((rec.0.id, c));
            let t = rec.now().saturating_sub(d);
            rec.push(Record::Open(Box::new(Open {
                t,
                c,
                ..open.clone()
            })));
        }
        if r.is_ok() {
            self.open = Some(open);
        }
        r
    }

    fn close(&mut self) -> Result<()> {
        self.end_burst();
        // Only a connection the recording knows about.
        if let (Some(rec), Some((id, c)), true) = (self.slot.get(), self.conn, self.open.is_some())
        {
            if id == rec.0.id {
                rec.push(Record::Close { t: rec.now(), c });
            }
        }
        self.conn = None;
        self.open = None;
        self.inner.get_mut().close()
    }

    fn battery_millivolts(&mut self) -> Result<Option<u32>> {
        let r = self.inner.get_mut().battery_millivolts();
        if let Some((rec, c)) = self.active() {
            rec.push(Record::Volt {
                t: rec.now(),
                c,
                mv: r.as_ref().ok().copied().flatten(),
                e: r.as_ref().err().map(|e| self.failure(e)),
            });
        }
        r
    }

    fn read_ecu_id(&mut self) -> Result<EcuId> {
        let Some((rec, c)) = self.active() else {
            return self.inner.get_mut().read_ecu_id();
        };
        let t = rec.now();
        let r = self.inner.get_mut().read_ecu_id();
        rec.push(Record::Id {
            t,
            c,
            id: r.as_ref().ok().cloned().map(Box::new),
            e: r.as_ref().err().map(|e| self.failure(e)),
            d: elapsed_us(&rec, t),
        });
        r
    }

    fn read_memory(
        &mut self,
        region: MemoryRegion,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<Vec<u8>> {
        let Some((rec, c)) = self.active() else {
            return self.inner.get_mut().read_memory(region, progress);
        };
        let t = rec.now();
        let r = self.inner.get_mut().read_memory(region, progress);
        rec.push(match &r {
            Ok(b) if b.len() > MAX_BLOCK => Record::Gap {
                t,
                c,
                why: format!(
                    "a block read of {} bytes at 0x{:X}: keep its image file instead",
                    b.len(),
                    region.address
                ),
            },
            _ => Record::Mem {
                t,
                c,
                addr: region.address,
                len: region.length,
                a: r.as_ref().ok().cloned().unwrap_or_default(),
                e: r.as_ref().err().map(|e| self.failure(e)),
                d: elapsed_us(&rec, t),
            },
        });
        r
    }

    fn write_memory(
        &mut self,
        region: MemoryRegion,
        data: &[u8],
        progress: &mut dyn FnMut(Progress),
    ) -> Result<()> {
        if let Some((rec, c)) = self.active() {
            rec.push(Record::Gap {
                t: rec.now(),
                c,
                why: format!(
                    "a block write of {} bytes at 0x{:X}",
                    data.len(),
                    region.address
                ),
            });
        }
        self.inner.get_mut().write_memory(region, data, progress)
    }

    fn plan_read_memory(&mut self, region: MemoryRegion) -> Option<Result<Vec<String>>> {
        self.inner.get_mut().plan_read_memory(region)
    }

    fn diag(&mut self) -> Option<&mut dyn DiagTransport> {
        self.inner.get_mut().diag()?;
        Some(self)
    }

    fn can_monitor(&mut self) -> Option<&mut dyn CanMonitor> {
        self.inner.get_mut().can_monitor()?;
        Some(self)
    }

    fn kline(&mut self) -> Option<&mut dyn KLineRaw> {
        let k = self.inner.get_mut().kline()?;
        self.echoes = k.echoes();
        self.max_write = k.max_write();
        Some(self)
    }

    fn set_seed_key(&mut self, seed_key: Box<dyn SeedKey>) -> bool {
        self.inner.get_mut().set_seed_key(seed_key)
    }
}

impl DiagTransport for RecordingInterface {
    fn request(&mut self, req: &[u8], timeout_ms: u64) -> Result<Vec<u8>> {
        let Some((rec, c)) = self.active() else {
            let t = self.inner.get_mut().diag().ok_or_else(no_transport)?;
            return t.request(req, timeout_ms);
        };
        let t = rec.now();
        let drv = self.inner.get_mut().diag().ok_or_else(no_transport)?;
        let r = drv.request(req, timeout_ms);
        let late = drv.take_late_replies();
        let d = elapsed_us(&rec, t);
        for a in late.into_iter().filter(|a| !is_security_message(a)) {
            rec.push(Record::Late { t, c, a });
        }
        rec.push(if req.first().is_some_and(|s| is_security_request(*s)) {
            Record::Gap {
                t,
                c,
                why: "a security-access exchange".into(),
            }
        } else if req.len() > MAX_REQUEST {
            Record::Gap {
                t,
                c,
                why: format!("a request of {} bytes (service {:02X})", req.len(), req[0]),
            }
        } else {
            let e = r.as_ref().err().map(|e| self.failure(e));
            Record::X(Box::new(Exchange {
                t,
                c,
                q: req.to_vec(),
                a: r.as_ref().ok().cloned().unwrap_or_default(),
                e,
                to: timeout_ms,
                d,
            }))
        });
        r
    }

    fn take_late_replies(&mut self) -> Vec<Vec<u8>> {
        let d = self.inner.get_mut().diag();
        d.map(|t| t.take_late_replies()).unwrap_or_default()
    }
}

impl KLineRaw for RecordingInterface {
    fn set_baud(&mut self, baud: u32) -> Result<()> {
        let k = self.inner.get_mut().kline().ok_or_else(no_transport)?;
        k.set_baud(baud)
    }

    fn clear_input(&mut self) -> Result<()> {
        self.end_burst();
        let k = self.inner.get_mut().kline().ok_or_else(no_transport)?;
        k.clear_input()
    }

    fn write(&mut self, bytes: &[u8]) -> Result<()> {
        self.end_burst();
        if let Some((rec, c)) = self.active() {
            self.burst = Some(Burst {
                t: rec.now(),
                rec,
                c,
                w: bytes.to_vec(),
                r: Vec::new(),
                d: 0,
                echo: self.echoes,
            });
        }
        let k = self.inner.get_mut().kline().ok_or_else(no_transport)?;
        k.write(bytes)
    }

    fn read(&mut self, buf: &mut [u8], timeout_ms: u64) -> Result<usize> {
        let k = self.inner.get_mut().kline().ok_or_else(no_transport)?;
        let n = k.read(buf, timeout_ms)?;
        if let Some(b) = &mut self.burst {
            b.r.extend_from_slice(&buf[..n]);
            b.d = elapsed_us(&b.rec, b.t);
        }
        Ok(n)
    }

    fn echoes(&self) -> bool {
        self.echoes
    }

    fn max_write(&self) -> Option<usize> {
        self.max_write
    }
}

impl CanMonitor for RecordingInterface {
    fn start(&mut self, opts: &MonitorOpts) -> Result<()> {
        self.redact.secrets = opts
            .option("port")
            .map(str::to_string)
            .into_iter()
            .collect();
        self.guard = FrameGuard::default();
        self.mon_dropped = 0;
        self.conn = None;
        let r = self.with_mon(|m| m.start(opts)).ok_or_else(no_transport)?;
        if let Some((rec, c)) = self.active() {
            let (ch, listen) = self
                .with_mon(|m| (m.channel(), m.listen_only().as_str()))
                .unwrap_or_default();
            rec.push(Record::Mon {
                t: rec.now(),
                c,
                drv: self.info().id,
                rate: opts.resolved_bitrate(),
                // A serial port's name can hold the adapter's serial number.
                ch: if opts.option("port") == Some(&ch) && !ch.starts_with("can") {
                    "can0".into()
                } else {
                    ch
                },
                listen: listen.into(),
                e: r.as_ref().err().map(|e| self.failure(e)),
            });
        }
        r
    }

    fn next_frame(&mut self, timeout_ms: u64) -> Result<Option<TimedFrame>> {
        let r = self
            .with_mon(|m| m.next_frame(timeout_ms))
            .ok_or_else(no_transport)?;
        if let Ok(Some(f)) = &r {
            // Followed also while nothing is recorded: recording may start in
            // the middle of a message.
            let hidden = self.guard.hides(f);
            if let Some((rec, c)) = self.active() {
                rec.push(if hidden {
                    Record::Gap {
                        t: rec.now(),
                        c,
                        why: format!("a security-access frame on {:03X}", f.id()),
                    }
                } else {
                    Record::F(Frame {
                        c,
                        t: f.ts_us,
                        i: f.id(),
                        x: f.extended,
                        r: f.rtr,
                        fd: match (f.frame.fd, f.frame.brs) {
                            (false, _) => 0,
                            (true, false) => 1,
                            (true, true) => 2,
                        },
                        d: f.data().to_vec(),
                    })
                });
            }
        }
        r
    }

    fn stop(&mut self) -> Result<()> {
        let dropped = self.dropped();
        if dropped > self.mon_dropped {
            if let Some((rec, c)) = self.active() {
                rec.push(Record::Gap {
                    t: rec.now(),
                    c,
                    why: format!("{dropped} frames lost by the adapter"),
                });
            }
            self.mon_dropped = dropped;
        }
        self.with_mon(|m| m.stop()).ok_or_else(no_transport)?
    }

    fn wall_base_us(&self) -> u64 {
        self.with_mon(|m| m.wall_base_us()).unwrap_or(0)
    }

    fn dropped(&self) -> u64 {
        self.with_mon(|m| m.dropped()).unwrap_or(0)
    }

    fn listen_only(&self) -> ListenOnly {
        self.with_mon(|m| m.listen_only())
            .unwrap_or(ListenOnly::NotGuaranteed)
    }

    fn channel(&self) -> String {
        self.with_mon(|m| m.channel()).unwrap_or_default()
    }

    fn describe(&self) -> String {
        self.with_mon(|m| m.describe()).unwrap_or_default()
    }
}

impl Drop for RecordingInterface {
    fn drop(&mut self) {
        self.end_burst();
    }
}
