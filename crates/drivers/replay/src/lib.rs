//! # opentune-driver-replay — session recordings
//!
//! Records a diagnostic session through any driver, and plays the file back
//! as a driver of its own (id `replay`), so a car visit can be used at home
//! and in tests.
//!
//! * **Recording** ([`recorder`]): a [`RecordingInterface`] goes around the
//!   driver (the registry does it, [`Slot::attach`]) and passes everything
//!   through. It writes one line per request with its answer or error and its
//!   timing, the connections with their addresses, late replies, battery
//!   readings, the driver's own identity read and, during a bus capture, every
//!   CAN frame. Security-access exchanges are noted without their contents.
//! * **Replay** ([`ReplayDriver`]): answers from the recording, looked up by
//!   module and request. A request that was recorded several times gets its
//!   answers in recorded order, then starts over. A request that was not
//!   recorded fails with [`Error::NotRecorded`]; nothing is ever made up.
//! * **Read-only**: only the services on the shared read-only list pass
//!   ([`refuse_on_replay`]). A recorded write is refused as well.
//! * **Sanitizing** ([`sanitize()`]): replaces the VIN and the serial numbers it
//!   can recognise, so a recording can be shared.
//!
//! The file format is described in [`format`] and `docs/SESSION-REPLAY.md`.
//!
//! ## Options ([`ConnectConfig::options`])
//!
//! - `file` (or `port`, so an app's Port field works): the recording.
//! - `timing`: `fast` (the default: answer at once) or `recorded` (take as
//!   long as the car did, timeouts included). An app can change the default
//!   with [`set_default_timing`].
//! - `repeat`: `loop` (the default) or `stop`: fail when a request is asked
//!   more often than it was recorded.
//!
//! Apps open a driver once per module and again after an error, so the
//! position in a recording is shared by every driver opened on the same file
//! until [`rewind`] is called or the file changes.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod format;
pub mod info;
pub mod recorder;
pub mod sanitize;

mod car;

pub use format::{Recording, EXTENSION};
pub use info::Info;
pub use recorder::{Recorder, RecordingInterface, Slot, Status, PRIVACY_NOTE};
pub use sanitize::sanitize;

use car::Car;
use opentune_core::protocol::kline::KLineRaw;
use opentune_core::protocol::readonly::refuse_ecu_changing;
use opentune_core::protocol::DiagTransport;
use opentune_core::{
    CanMonitor, Capabilities, ConnectConfig, EcuId, Error, Interface, InterfaceInfo, ListenOnly,
    MemoryRegion, MonitorOpts, Progress, Result, TimedFrame, REPLAY_DRIVER,
};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime};

/// The registry id.
pub const DRIVER_ID: &str = REPLAY_DRIVER;
/// The registry description.
pub const DRIVER_NAME: &str = "Session recording (replay, read-only)";

/// How fast a recording plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Timing {
    /// Answer at once.
    #[default]
    Fast,
    /// Take as long as the car did.
    Recorded,
}

static RECORDED_BY_DEFAULT: AtomicBool = AtomicBool::new(false);

/// The [`Timing`] of every connection without a `timing` option, open ones too.
pub fn set_default_timing(t: Timing) {
    RECORDED_BY_DEFAULT.store(t == Timing::Recorded, Ordering::Relaxed);
}

/// The `timing` option; `None` follows [`set_default_timing`].
fn timing_of(opt: Option<&str>) -> Result<Option<Timing>> {
    match opt.map(str::trim).unwrap_or_default() {
        "" => Ok(None),
        "fast" => Ok(Some(Timing::Fast)),
        "recorded" => Ok(Some(Timing::Recorded)),
        other => Err(Error::Config(format!(
            "timing '{other}' must be fast or recorded"
        ))),
    }
}

/// `Err` unless `req` may be asked of a recording: the shared read-only list,
/// less programming sessions and security access, plus dynamic identifiers
/// (`2C`, which fast logging defines; it changes nothing the ECU keeps).
pub fn refuse_on_replay(req: &[u8]) -> Result<()> {
    let refuse = |why: String| Err(Error::Safety(format!("replay is read-only: {why}")));
    match req {
        [0x2C, ..] => Ok(()),
        [0x27, ..] => refuse("security access is never recorded".into()),
        [0x10, s, ..] if matches!(s & 0x7F, 0x02 | 0x05) => {
            refuse(format!("programming session {s:02X} was refused"))
        }
        _ => match refuse_ecu_changing(req) {
            Ok(()) => Ok(()),
            Err(_) => refuse(match req.first() {
                Some(sid) => format!("service {sid:02X} can change something in a car"),
                None => "empty request".into(),
            }),
        },
    }
}

type SharedCar = Arc<Mutex<Car>>;
type CarTable = HashMap<PathBuf, (u64, Option<SystemTime>, SharedCar)>;

fn cars() -> &'static Mutex<CarTable> {
    static CARS: OnceLock<Mutex<CarTable>> = OnceLock::new();
    CARS.get_or_init(Default::default)
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The most requests [`take_not_recorded`] remembers.
const MAX_MISSING: usize = 1000;

/// What was asked and not recorded: everything, and how much was taken.
static MISSING: Mutex<(Vec<String>, usize)> = Mutex::new((Vec::new(), 0));

fn note_missing(what: &str) {
    let mut m = lock(&MISSING);
    if m.0.len() < MAX_MISSING && !m.0.iter().any(|w| w == what) {
        m.0.push(what.into());
    }
}

/// Requests that were not in the recording, each one once, new since the last
/// call. Many reads show a module that gives an error as absent; an app shows
/// these too, so a gap in a recording is not taken for one in the car.
pub fn take_not_recorded() -> Vec<String> {
    let mut m = lock(&MISSING);
    let new = m.0[m.1..].to_vec();
    m.1 = m.0.len();
    new
}

/// Start the recording at `path` from the beginning, also for drivers that
/// have it open.
pub fn rewind(path: &Path) {
    *lock(&MISSING) = Default::default();
    let key = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let car = lock(cars()).get(&key).map(|(_, _, car)| car.clone());
    if let Some(car) = car {
        lock(&car).rewind();
    }
}

/// The recording at `path`, loaded once and again when the file changes.
fn shared_car(path: &str) -> Result<SharedCar> {
    let path = path.trim();
    if path.is_empty() {
        return Err(Error::Config(
            "no recording chosen: give its file name as the port".into(),
        ));
    }
    let key = Path::new(path)
        .canonicalize()
        .map_err(|e| Error::Config(format!("recording {path}: {e}")))?;
    let meta = std::fs::metadata(&key)?;
    let stamp = (meta.len(), meta.modified().ok());
    let mut table = lock(cars());
    if let Some((len, time, car)) = table.get(&key) {
        if (*len, *time) == stamp {
            return Ok(car.clone());
        }
    }
    let rec = Recording::load(&key).map_err(Error::Config)?;
    let car = Arc::new(Mutex::new(Car::new(&rec, &key)));
    table.insert(key, (stamp.0, stamp.1, car.clone()));
    Ok(car)
}

fn as_recorded(t: Option<Timing>) -> bool {
    t.map_or_else(
        || RECORDED_BY_DEFAULT.load(Ordering::Relaxed),
        |t| t == Timing::Recorded,
    )
}

/// Wait the `us` something took in the car (a minute at most), or not at all.
fn pause(t: Option<Timing>, us: u64) {
    if as_recorded(t) {
        std::thread::sleep(Duration::from_micros(us.min(60_000_000)));
    }
}

struct Session {
    car: SharedCar,
    link: usize,
    timing: Option<Timing>,
    once: bool,
    /// Raw K-line: bytes waiting to be read.
    kline_in: VecDeque<u8>,
    echoes: bool,
}

/// The `replay` driver. See the crate docs.
#[derive(Default)]
pub struct ReplayDriver {
    session: Option<Session>,
    monitor: ReplayMonitor,
}

impl ReplayDriver {
    /// A driver that opens the recording its options name.
    pub fn new() -> Self {
        Self::default()
    }

    fn session(&mut self) -> Result<&mut Session> {
        self.session.as_mut().ok_or(Error::NotConnected)
    }
}

impl Interface for ReplayDriver {
    fn info(&self) -> InterfaceInfo {
        InterfaceInfo {
            id: DRIVER_ID.into(),
            display_name: "Session recording".into(),
            firmware: self.session.as_ref().map(|s| lock(&s.car).title.clone()),
            serial: None,
        }
    }

    fn capabilities(&self) -> Capabilities {
        // What a recording can hold: a transport that was not recorded fails
        // with "not in this recording", not as something the driver lacks.
        Capabilities {
            can: true,
            kline: true,
            vwtp20: true,
            ..self
                .session
                .as_ref()
                .map(|s| lock(&s.car).caps)
                .unwrap_or_default()
        }
    }

    fn open(&mut self, cfg: &ConnectConfig) -> Result<()> {
        self.session = None;
        let opt = |k: &str| cfg.options.get(k).map(String::as_str);
        let timing = timing_of(opt("timing"))?;
        let once = match opt("repeat").map(str::trim).unwrap_or_default() {
            "" | "loop" => false,
            "stop" => true,
            other => {
                return Err(Error::Config(format!(
                    "repeat '{other}' must be loop or stop"
                )))
            }
        };
        let car = shared_car(opt("file").or_else(|| opt("port")).unwrap_or_default())?;
        let (link, d, failed) = lock(&car).open(cfg);
        pause(timing, d);
        if let Some(e) = failed {
            return Err(e);
        }
        let echoes = lock(&car).echoes(link);
        self.session = Some(Session {
            car,
            link,
            timing,
            once,
            kline_in: VecDeque::new(),
            echoes,
        });
        Ok(())
    }

    fn close(&mut self) -> Result<()> {
        self.session = None;
        Ok(())
    }

    /// The recorded voltages in turn; `None` when there are none.
    fn battery_millivolts(&mut self) -> Result<Option<u32>> {
        let s = self.session()?;
        let v = lock(&s.car).voltage();
        v
    }

    /// The driver's own identity read, when it was recorded.
    fn read_ecu_id(&mut self) -> Result<EcuId> {
        let s = self.session()?;
        let (r, d) = lock(&s.car).ecu_id(s.link)?;
        pause(s.timing, d);
        r
    }

    /// A block read of exactly this region, when it was recorded.
    fn read_memory(
        &mut self,
        region: MemoryRegion,
        _progress: &mut dyn FnMut(Progress),
    ) -> Result<Vec<u8>> {
        let s = self.session()?;
        let (r, d) = lock(&s.car).memory(s.link, region)?;
        pause(s.timing, d);
        r
    }

    fn write_memory(
        &mut self,
        _region: MemoryRegion,
        _data: &[u8],
        _progress: &mut dyn FnMut(Progress),
    ) -> Result<()> {
        Err(Error::Safety(
            "replay is read-only: a recording cannot be written to".into(),
        ))
    }

    fn diag(&mut self) -> Option<&mut dyn DiagTransport> {
        self.session.as_mut().map(|s| s as &mut dyn DiagTransport)
    }

    fn kline(&mut self) -> Option<&mut dyn KLineRaw> {
        self.session.as_mut().map(|s| s as &mut dyn KLineRaw)
    }

    fn can_monitor(&mut self) -> Option<&mut dyn CanMonitor> {
        Some(&mut self.monitor)
    }
}

impl DiagTransport for Session {
    fn request(&mut self, req: &[u8], _timeout_ms: u64) -> Result<Vec<u8>> {
        refuse_on_replay(req)?;
        let (r, d) = lock(&self.car).answer(self.link, req, self.once)?;
        pause(self.timing, d);
        r
    }
}

impl KLineRaw for Session {
    fn set_baud(&mut self, _baud: u32) -> Result<()> {
        Ok(())
    }

    fn clear_input(&mut self) -> Result<()> {
        self.kline_in.clear();
        Ok(())
    }

    fn write(&mut self, bytes: &[u8]) -> Result<()> {
        if !recorder::is_ssm_read(bytes) {
            return Err(Error::Safety(
                "replay is read-only: only Subaru SSM reads can be sent on the raw K-line".into(),
            ));
        }
        let (r, d) = lock(&self.car).kline(self.link, bytes, self.once)?;
        self.kline_in = r.into();
        pause(self.timing, d);
        Ok(())
    }

    fn read(&mut self, buf: &mut [u8], timeout_ms: u64) -> Result<usize> {
        let n = buf.len().min(self.kline_in.len());
        if n == 0 {
            return Err(Error::Timeout(timeout_ms));
        }
        for (b, x) in buf.iter_mut().zip(self.kline_in.drain(..n)) {
            *b = x;
        }
        Ok(n)
    }

    fn echoes(&self) -> bool {
        self.echoes
    }
}

/// Plays the recorded bus captures, one after the other, once.
#[derive(Default)]
pub struct ReplayMonitor {
    run: Option<MonitorRun>,
}

struct MonitorRun {
    frames: Arc<Vec<TimedFrame>>,
    next: usize,
    opts: MonitorOpts,
    timing: Option<Timing>,
    start: Instant,
    wall_base_us: u64,
    title: String,
}

impl CanMonitor for ReplayMonitor {
    fn start(&mut self, opts: &MonitorOpts) -> Result<()> {
        self.run = None;
        let path = opts.option("file").or_else(|| opts.option("port"));
        let timing = timing_of(opts.option("timing"))?;
        let car = shared_car(path.unwrap_or_default())?;
        let car = lock(&car);
        if car.frames.is_empty() {
            let what = "raw CAN frames: no bus capture ran while this was recorded";
            note_missing(what);
            return Err(Error::NotRecorded(what.into()));
        }
        self.run = Some(MonitorRun {
            frames: car.frames.clone(),
            next: 0,
            opts: opts.clone(),
            timing,
            start: Instant::now(),
            wall_base_us: opentune_core::monitor::unix_us(SystemTime::now()),
            title: car.title.clone(),
        });
        Ok(())
    }

    fn next_frame(&mut self, timeout_ms: u64) -> Result<Option<TimedFrame>> {
        let r = self.run.as_mut().ok_or(Error::NotConnected)?;
        let deadline = r.start.elapsed() + Duration::from_millis(timeout_ms);
        while let Some(f) = r.frames.get(r.next) {
            if !r.opts.accepts(f.id()) {
                r.next += 1;
                continue;
            }
            if as_recorded(r.timing) {
                let due = Duration::from_micros(f.ts_us);
                if due > deadline {
                    break;
                }
                std::thread::sleep(due.saturating_sub(r.start.elapsed()));
            }
            r.next += 1;
            return Ok(Some(f.clone()));
        }
        // Nothing (more) in time: a quiet bus.
        std::thread::sleep(deadline.saturating_sub(r.start.elapsed()));
        Ok(None)
    }

    fn stop(&mut self) -> Result<()> {
        self.run = None;
        Ok(())
    }

    fn wall_base_us(&self) -> u64 {
        self.run.as_ref().map_or(0, |r| r.wall_base_us)
    }

    fn listen_only(&self) -> ListenOnly {
        ListenOnly::Simulated
    }

    fn describe(&self) -> String {
        self.run
            .as_ref()
            .map(|r| format!("Session recording: {}", r.title))
            .unwrap_or_default()
    }
}
