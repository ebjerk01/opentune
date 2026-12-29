//! Record from the simulators, play the file back, and get the same results.
use opentune_core::obd::ObdSession;
use opentune_core::protocol::ssm::{SsmClient, SsmKLine, ECU};
use opentune_core::protocol::ssmsim::SsmSim;
use opentune_core::protocol::{DiagTransport, EngineReader};
use opentune_core::{
    ConnectConfig, CoreDiag, Error, Interface, MemoryRegion, MonitorOpts, Registry, Result,
};
use opentune_diag::autoscan::{scan_each, scan_module, VehicleModules, VehicleScan};
use opentune_driver_replay::format::{Failure, Line, Record};
use opentune_driver_replay::recorder::Sink;
use opentune_driver_replay::{
    rewind, sanitize, sanitize::WARNING, Info, Recorder, Recording, RecordingInterface,
    ReplayDriver, Slot,
};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A folder of its own for each test, removed at the end.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let p = std::env::temp_dir().join(format!("ot-replay-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn registry(slot: Option<&Slot>) -> Registry {
    let mut r = Registry::new();
    r.register("vcar", "", || {
        Box::new(opentune_driver_vcar::VcarDriver::new())
    });
    r.register("udssim", "", || {
        Box::new(opentune_udssim::UdssimDriver::new())
    });
    r.register("replay", "", || Box::new(ReplayDriver::new()));
    if let Some(s) = slot {
        s.attach(&mut r);
    }
    r
}

fn config(port: &str, tx: u32, rx: u32) -> ConnectConfig {
    let mut c = ConnectConfig {
        tx_id: tx,
        rx_id: rx,
        ..ConnectConfig::default()
    };
    c.options.insert("port".into(), port.into());
    c
}

fn open(r: &Registry, driver: &str, cfg: &ConnectConfig) -> Box<dyn Interface> {
    let mut d = r.make(driver).unwrap();
    d.open(cfg).unwrap();
    d
}

fn replay(path: &Path, tx: u32, rx: u32) -> Box<dyn Interface> {
    open(
        &registry(None),
        "replay",
        &config(path.to_str().unwrap(), tx, rx),
    )
}

fn ask(d: &mut dyn Interface, req: &[u8]) -> Result<Vec<u8>> {
    d.diag().unwrap().request(req, 100)
}

/// Record what `f` does, and return the file.
fn record(dir: &Dir, f: impl FnOnce(&Registry)) -> PathBuf {
    let path = dir.file("car.otrec");
    let slot = Slot::new();
    slot.set(Recorder::start(&path, "test", None).unwrap());
    f(&registry(Some(&slot)));
    let st = slot.take().unwrap().finish();
    assert_eq!(st.error, None);
    assert_eq!(st.dropped, 0);
    path
}

fn autoscan(r: &Registry, driver: &str, port: &str) -> VehicleScan {
    let pack = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../packs/vcar-demo/modules/vcar-demo.json");
    let mods = VehicleModules::from_json(&std::fs::read_to_string(pack).unwrap()).unwrap();
    scan_each(&mods, |m| {
        let mut d = r.make(driver).unwrap();
        d.open(&config(port, m.req_id, m.resp_id))
            .map_err(|e| e.to_string())?;
        let mut diag = CoreDiag::new(d.diag().unwrap(), 60);
        Ok(scan_module(&mut diag, m))
    })
}

fn live(r: &Registry, driver: &str, port: &str) -> Vec<String> {
    let mut d = open(r, driver, &config(port, 0x7DF, 0x7E8));
    let mut diag = CoreDiag::new(d.diag().unwrap(), 100);
    let mut s = ObdSession::new();
    (0..5)
        .map(|_| format!("{:?}", s.read_pids(&mut diag, &[0x0C, 0x0D, 0x05])))
        .collect()
}

#[test]
fn a_recorded_car_answers_like_the_car() {
    let dir = Dir::new("same");
    let mut want = None;
    let path = record(&dir, |r| {
        let id = open(r, "vcar", &config("demo@rec-same", 0x7E0, 0x7E8))
            .read_ecu_id()
            .unwrap();
        want = Some((
            autoscan(r, "vcar", "demo@rec-same"),
            live(r, "vcar", "demo@rec-same"),
            id,
        ));
    });
    let (scan, values, id) = want.unwrap();
    let r = registry(None);
    let port = path.to_str().unwrap();
    // Live data first, and twice: another order than recorded, and more often.
    for _ in 0..2 {
        assert_eq!(live(&r, "replay", port), values);
    }
    assert_eq!(
        format!("{:?}", autoscan(&r, "replay", port)),
        format!("{scan:?}")
    );
    let got = open(&r, "replay", &config(port, 0x7E0, 0x7E8))
        .read_ecu_id()
        .unwrap();
    assert_eq!(got, id);

    let info = Info::of(&Recording::load(&path).unwrap());
    assert_eq!(info.runs, 1);
    assert_eq!(info.drivers, ["vcar"]);
    assert!(info.modules.iter().any(|m| m.timeouts > 0), "{info}");
    assert!(!info.sanitized && !info.cut_off && info.interrupted_runs == 0);
    assert!(info.to_string().contains("Private"), "{info}");
}

#[test]
fn repeated_requests_get_their_answers_in_turn_and_unknown_ones_fail() {
    struct Counter(u8);
    impl DiagTransport for Counter {
        fn request(&mut self, req: &[u8], t: u64) -> Result<Vec<u8>> {
            self.0 += 1;
            match self.0 {
                2 => Err(Error::Timeout(t)),
                3 => Err(Error::Io(std::io::Error::other("cable gone"))),
                4 => Err(Error::NegativeResponse {
                    service: req[0],
                    code: 0x22,
                    name: "",
                }),
                n => Ok(vec![0x62, req[1], req[2], n]),
            }
        }
    }
    let dir = Dir::new("turns");
    let path = dir.file("a.otrec");
    let slot = Slot::new();
    slot.set(Recorder::start(&path, "test", None).unwrap());
    let mut d = RecordingInterface::new(Box::new(Fake::new(Counter(0))), slot.clone());
    d.open(&config("/dev/ttyUSB-SERIAL77", 0x7E0, 0x7E8))
        .unwrap();
    let req = [0x22, 0xF1, 0x00];
    let want: Vec<String> = (0..5).map(|_| format!("{:?}", ask(&mut d, &req))).collect();
    d.close().unwrap();
    slot.take().unwrap().finish();
    // The port can name the adapter's serial number.
    assert!(!std::fs::read_to_string(&path).unwrap().contains("SERIAL77"));

    let named = |s: &str| s.replace("conditionsNotCorrect", "");
    let mut r = replay(&path, 0x7E0, 0x7E8);
    for round in 0..2 {
        for w in &want {
            let got = named(&format!("{:?}", ask(r.as_mut(), &req)));
            assert_eq!(&got, w, "round {round}");
        }
    }
    // Asked for something else: no answer is made up.
    let e = ask(r.as_mut(), &[0x22, 0xF1, 0x01]).unwrap_err();
    assert!(matches!(e, Error::NotRecorded(_)));
    assert_eq!(
        e.to_string(),
        "not in this recording: the request 22 F1 01 to ISO-TP 7E0/7E8"
    );
    let e = ask(replay(&path, 0x7E1, 0x7E9).as_mut(), &req).unwrap_err();
    assert!(
        e.to_string()
            .contains("nothing was recorded there (recorded: ISO-TP 7E0/7E8)"),
        "{e}"
    );
    // repeat=stop: not more often than the car was asked.
    rewind(&path);
    let mut cfg = config(path.to_str().unwrap(), 0x7E0, 0x7E8);
    cfg.options.insert("repeat".into(), "stop".into());
    let mut r = open(&registry(None), "replay", &cfg);
    for _ in 0..5 {
        let _ = ask(r.as_mut(), &req);
    }
    let e = ask(r.as_mut(), &req).unwrap_err();
    assert!(matches!(e, Error::NotRecorded(_)), "{e}");
}

/// A driver around any transport.
struct Fake<T>(T, bool);

impl<T> Fake<T> {
    fn new(t: T) -> Self {
        Self(t, false)
    }
}

impl<T: DiagTransport> Interface for Fake<T> {
    fn info(&self) -> opentune_core::InterfaceInfo {
        opentune_core::InterfaceInfo {
            id: "fake".into(),
            display_name: "Fake".into(),
            firmware: None,
            serial: Some("ADAPTER-SERIAL".into()),
        }
    }
    fn capabilities(&self) -> opentune_core::Capabilities {
        opentune_core::Capabilities {
            can: true,
            ..Default::default()
        }
    }
    fn open(&mut self, _: &ConnectConfig) -> Result<()> {
        self.1 = true;
        Ok(())
    }
    fn close(&mut self) -> Result<()> {
        self.1 = false;
        Ok(())
    }
    fn read_ecu_id(&mut self) -> Result<opentune_core::EcuId> {
        Err(Error::Unsupported("none".into()))
    }
    fn read_memory(
        &mut self,
        r: MemoryRegion,
        _: &mut dyn FnMut(opentune_core::Progress),
    ) -> Result<Vec<u8>> {
        Ok(vec![0x5A; r.length as usize])
    }
    fn write_memory(
        &mut self,
        _: MemoryRegion,
        _: &[u8],
        _: &mut dyn FnMut(opentune_core::Progress),
    ) -> Result<()> {
        Ok(())
    }
    fn diag(&mut self) -> Option<&mut dyn DiagTransport> {
        self.1.then_some(&mut self.0 as &mut dyn DiagTransport)
    }
}

/// Answers every request with its positive response and no data.
struct Yes;
impl DiagTransport for Yes {
    fn request(&mut self, req: &[u8], _: u64) -> Result<Vec<u8>> {
        let mut a = req.to_vec();
        a[0] |= 0x40;
        Ok(a)
    }
}

#[test]
fn replay_refuses_every_write_even_a_recorded_one() {
    let dir = Dir::new("writes");
    let writes: &[&[u8]] = &[
        &[0x2E, 0xF1, 0x90, 1],
        &[0x3B, 0x9A, 1],
        &[0x3D, 0, 0, 1],
        &[0x14, 0xFF, 0xFF, 0xFF],
        &[0x04],
        &[0x31, 0x01, 0xFF, 0x00],
        &[0x31, 0xB8, 0, 0],
        &[0x2F, 0x01, 0x02, 0x03],
        &[0x30, 0x01, 0x07],
        &[0x34, 0x00, 0x44],
        &[0x11, 0x01],
        &[0x28, 0x03, 0x01],
        &[0x85, 0x02],
        &[0x10, 0x02],
        &[0x10, 0x85],
        &[0xB8, 0, 0, 1, 2],
    ];
    let path = dir.file("w.otrec");
    let slot = Slot::new();
    slot.set(Recorder::start(&path, "test", None).unwrap());
    let mut d = RecordingInterface::new(Box::new(Fake::new(Yes)), slot.clone());
    d.open(&config("x", 0x7E0, 0x7E8)).unwrap();
    for w in writes {
        ask(&mut d, w).unwrap();
    }
    slot.take().unwrap().finish();
    let mut r = replay(&path, 0x7E0, 0x7E8);
    for w in writes {
        let e = ask(r.as_mut(), w).unwrap_err();
        assert!(matches!(e, Error::Safety(_)), "{w:02X?}: {e}");
        assert!(e.to_string().contains("read-only"), "{e}");
    }
    let e = r
        .write_memory(MemoryRegion::new(0, 1), &[0], &mut |_| {})
        .unwrap_err();
    assert!(matches!(e, Error::Safety(_)), "{e}");
    assert!(!r.capabilities().write_memory);
    let info = Info::of(&Recording::load(&path).unwrap());
    assert_eq!(info.modules[0].not_replayed, writes.len());
}

#[test]
fn security_access_is_never_written_down() {
    let dir = Dir::new("security");
    let path = record(&dir, |r| {
        let mut d = open(r, "udssim", &config("rec-sec", 0x7E0, 0x7E8));
        ask(d.as_mut(), &[0x10, 0x03]).unwrap();
        let seed = ask(d.as_mut(), &[0x27, 0x11]).unwrap();
        let mut key = vec![0x27, 0x12];
        key.extend(seed[2..].iter().map(|b| b ^ 0xA5));
        ask(d.as_mut(), &key).unwrap();
        ask(d.as_mut(), &[0x22, 0xF1, 0x87]).unwrap();
    });
    let rec = Recording::load(&path).unwrap();
    for (_, r) in rec.records() {
        if let Record::X(x) = r {
            assert!(!matches!(x.q[0], 0x27 | 0x29), "{x:?}");
        }
    }
    let gaps = &Info::of(&rec).gaps;
    assert_eq!(gaps.get("a security-access exchange"), Some(&2), "{gaps:?}");
    let e = ask(replay(&path, 0x7E0, 0x7E8).as_mut(), &[0x27, 0x11]).unwrap_err();
    assert!(e.to_string().contains("never recorded"), "{e}");
}

#[test]
fn a_file_cut_anywhere_still_loads_and_can_be_continued() {
    let dir = Dir::new("cut");
    let ask_two = |r: &Registry| {
        let mut d = open(r, "udssim", &config("rec-cut", 0x7E0, 0x7E8));
        for did in [0x87, 0x88] {
            ask(d.as_mut(), &[0x22, 0xF1, did]).unwrap();
        }
    };
    let path = record(&dir, ask_two);
    let whole = std::fs::read(&path).unwrap();
    let header = whole.iter().position(|b| *b == b'\n').unwrap();
    let mut before = 0;
    for n in header + 1..whole.len() {
        let rec = Recording::read(&whole[..n]).unwrap();
        assert_eq!(rec.damaged, 0, "cut at {n}");
        let ended = matches!(whole[n - 1], b'\n' | b'}');
        assert!(ended || rec.cut_off, "cut at {n}");
        assert!(rec.lines.len() >= before);
        before = rec.lines.len();
    }
    assert!(Recording::read(&whole[..header / 2]).is_err());

    // Power went while the last answers were written; the next run goes on.
    let cut = whole.len() - 40;
    std::fs::write(&path, &whole[..cut]).unwrap();
    record(&dir, ask_two);
    let rec = Recording::load(&path).unwrap();
    let info = Info::of(&rec);
    assert_eq!((info.runs, info.interrupted_runs), (2, 1), "{info}");
    assert!(rec.damaged <= 1 && !rec.cut_off);
    ask(replay(&path, 0x7E0, 0x7E8).as_mut(), &[0x22, 0xF1, 0x88]).unwrap();

    // Never write into something else, or into a file made to be shared.
    let other = dir.file("notes.txt");
    std::fs::write(&other, "my notes\n").unwrap();
    assert!(Recorder::start(&other, "test", None).is_err());
    assert_eq!(std::fs::read_to_string(&other).unwrap(), "my notes\n");
    assert!(Recorder::start(&fixture("golf-edc16u34-idle.otrec"), "t", None).is_err());
    // A newer format is named as such.
    let e = Recording::read(&b"{\"opentune_recording\":99}\n"[..]).unwrap_err();
    assert!(e.contains("update OpenTune"), "{e}");
}

/// Takes `room` bytes, then the disk is full.
struct SmallDisk(Arc<Mutex<Vec<u8>>>, usize);
impl Write for SmallDisk {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        let mut v = self.0.lock().unwrap();
        let n = b.len().min(self.1 - v.len());
        if n == 0 {
            return Err(std::io::Error::from_raw_os_error(if cfg!(windows) {
                112
            } else {
                28
            }));
        }
        v.extend(&b[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl Sink for SmallDisk {}

#[test]
fn a_full_disk_stops_the_recording_and_not_the_car() {
    let disk = Arc::new(Mutex::new(Vec::new()));
    let said = Arc::new(Mutex::new(Vec::<String>::new()));
    let heard = said.clone();
    let rec = Recorder::to_sink(
        Box::new(SmallDisk(disk.clone(), 1000)),
        Path::new("car.otrec"),
        "test",
        Some(Box::new(move |m| heard.lock().unwrap().push(m.into()))),
    )
    .unwrap();
    let slot = Slot::new();
    slot.set(rec.clone());
    let mut d = RecordingInterface::new(Box::new(Fake::new(Yes)), slot);
    d.open(&config("x", 0x7E0, 0x7E8)).unwrap();
    for i in 0..200u8 {
        ask(&mut d, &[0x22, 0xF1, i]).unwrap();
    }
    let st = rec.finish();
    let msg = st.error.unwrap();
    assert!(msg.contains("the disk is full"), "{msg}");
    assert_eq!(*said.lock().unwrap(), [msg]);
    ask(&mut d, &[0x22, 0xF1, 0x00]).unwrap();
    let kept = Recording::read(disk.lock().unwrap().as_slice()).unwrap();
    assert!(kept.lines.len() > 3 && kept.damaged == 0);
}

#[test]
fn recorded_timing_takes_as_long_as_the_car() {
    struct Slow;
    impl DiagTransport for Slow {
        fn request(&mut self, req: &[u8], t: u64) -> Result<Vec<u8>> {
            std::thread::sleep(Duration::from_millis(60));
            Yes.request(req, t)
        }
    }
    let dir = Dir::new("timing");
    let path = dir.file("t.otrec");
    let slot = Slot::new();
    slot.set(Recorder::start(&path, "test", None).unwrap());
    let mut d = RecordingInterface::new(Box::new(Fake::new(Slow)), slot.clone());
    d.open(&config("x", 0x7E0, 0x7E8)).unwrap();
    ask(&mut d, &[0x3E, 0x00]).unwrap();
    slot.take().unwrap().finish();
    for (timing, slow) in [("fast", false), ("recorded", true)] {
        let mut cfg = config(path.to_str().unwrap(), 0x7E0, 0x7E8);
        cfg.options.insert("timing".into(), timing.into());
        let mut r = open(&registry(None), "replay", &cfg);
        let t = Instant::now();
        ask(r.as_mut(), &[0x3E, 0x00]).unwrap();
        assert_eq!(t.elapsed() >= Duration::from_millis(60), slow, "{timing}");
    }
    let mut cfg = config(path.to_str().unwrap(), 0x7E0, 0x7E8);
    cfg.options.insert("timing".into(), "warp".into());
    assert!(ReplayDriver::new().open(&cfg).is_err());
}

#[test]
fn answers_depend_on_the_session_and_on_dynamic_identifiers() {
    let dir = Dir::new("state");
    let define = |a: u8| [0x2C, 0x01, 0xF2, 0x00, 0xF1, a, 1, 4];
    let read = [0x22, 0xF2, 0x00];
    let (mut one, mut two) = (Vec::new(), Vec::new());
    let path = record(&dir, |r| {
        let mut d = open(r, "udssim", &config("rec-state", 0x7E0, 0x7E8));
        ask(d.as_mut(), &[0x10, 0x03]).unwrap();
        ask(d.as_mut(), &define(0x87)).unwrap();
        one = ask(d.as_mut(), &read).unwrap();
        ask(d.as_mut(), &[0x2C, 0x03, 0xF2, 0x00]).unwrap();
        ask(d.as_mut(), &define(0x88)).unwrap();
        two = ask(d.as_mut(), &read).unwrap();
    });
    assert_ne!(one, two);
    let mut r = replay(&path, 0x7E0, 0x7E8);
    ask(r.as_mut(), &[0x10, 0x03]).unwrap();
    // The second definition alone: its record, not the first one's.
    ask(r.as_mut(), &define(0x88)).unwrap();
    assert_eq!(ask(r.as_mut(), &read).unwrap(), two);
    // Without a definition there is no answer to give.
    let mut r = replay(&path, 0x7E0, 0x7E8);
    assert!(matches!(ask(r.as_mut(), &read), Err(Error::NotRecorded(_))));
}

#[test]
fn recording_can_start_under_an_open_connection() {
    let dir = Dir::new("mid");
    let path = dir.file("m.otrec");
    let slot = Slot::new();
    let mut d = RecordingInterface::new(Box::new(Fake::new(Yes)), slot.clone());
    d.open(&config("x", 0x713, 0x77D)).unwrap();
    ask(&mut d, &[0x3E, 0x00]).unwrap();
    slot.set(Recorder::start(&path, "test", None).unwrap());
    ask(&mut d, &[0x22, 0xF1, 0x87]).unwrap();
    slot.take().unwrap().finish();
    ask(&mut d, &[0x22, 0xF1, 0x88]).unwrap();
    let mut r = replay(&path, 0x713, 0x77D);
    ask(r.as_mut(), &[0x22, 0xF1, 0x87]).unwrap();
    assert!(ask(r.as_mut(), &[0x3E, 0x00]).is_err());
    assert!(ask(r.as_mut(), &[0x22, 0xF1, 0x88]).is_err());
}

#[test]
fn block_reads_are_kept_when_small() {
    let dir = Dir::new("mem");
    let small = MemoryRegion::new(0x100, 64);
    let path = record(&dir, |r| {
        let mut d = open(r, "udssim", &config("rec-mem", 0x7E0, 0x7E8));
        d.read_memory(small, &mut |_| {}).unwrap();
        d.read_memory(MemoryRegion::new(0, 0x2000), &mut |_| {})
            .unwrap();
        assert_eq!(d.battery_millivolts().unwrap(), Some(12_600));
    });
    let mut r = replay(&path, 0x7E0, 0x7E8);
    let b = r.read_memory(small, &mut |_| {}).unwrap();
    assert_eq!(b, (0..64).collect::<Vec<u8>>());
    let e = r
        .read_memory(MemoryRegion::new(0, 0x2000), &mut |_| {})
        .unwrap_err();
    assert!(matches!(e, Error::NotRecorded(_)), "{e}");
    assert_eq!(r.battery_millivolts().unwrap(), Some(12_600));
}

#[test]
fn a_bus_capture_plays_back_frame_by_frame() {
    let dir = Dir::new("frames");
    let mut want = Vec::new();
    let path = record(&dir, |_| {});
    let slot = Slot::new();
    slot.set(Recorder::start(&path, "test", None).unwrap());
    let mut d = slot.wrap(Box::new(opentune_driver_mock::MockDriver::new()));
    let mon = d.can_monitor().unwrap();
    let mut opts = MonitorOpts::default();
    opts.options.insert("mock_frames".into(), "40".into());
    opts.options.insert("mock_realtime".into(), "off".into());
    mon.start(&opts).unwrap();
    while let Some(f) = mon.next_frame(1).unwrap() {
        want.push(f);
        if want.len() == 40 {
            break;
        }
    }
    mon.stop().unwrap();
    slot.take().unwrap().finish();

    let mut r = ReplayDriver::new();
    let mon = r.can_monitor().unwrap();
    let mut opts = MonitorOpts::default();
    opts.options
        .insert("port".into(), path.to_str().unwrap().into());
    mon.start(&opts).unwrap();
    let got: Vec<_> = std::iter::from_fn(|| mon.next_frame(1).unwrap()).collect();
    assert_eq!(got.len(), 40);
    assert_eq!(got, want);
    // A quiet bus after the last frame, and only the ids asked for.
    assert_eq!(mon.next_frame(1).unwrap(), None);
    opts.filter_ids = vec![want[0].id()];
    mon.start(&opts).unwrap();
    while let Some(f) = mon.next_frame(1).unwrap() {
        assert_eq!(f.id(), want[0].id());
    }
}

#[test]
fn subaru_ssm_on_the_raw_kline() {
    let dir = Dir::new("ssm");
    let path = dir.file("s.otrec");
    let slot = Slot::new();
    slot.set(Recorder::start(&path, "test", None).unwrap());
    let run = |d: &mut dyn Interface, port: &str| {
        d.open(&config(port, 0x7E0, 0x7E8)).unwrap();
        let mut k = SsmKLine::open(d.kline().unwrap(), ECU).unwrap();
        let mut c = SsmClient::new(&mut k, 500);
        let id = c.init().unwrap();
        let v = c.read_addresses(&[0x08, 0x0E, 0x0F]).unwrap();
        (id, v)
    };
    let mut d = slot.wrap(Box::new(SsmSim::demo()));
    let want = run(d.as_mut(), "x");
    drop(d);
    slot.take().unwrap().finish();
    let mut r = ReplayDriver::new();
    assert_eq!(run(&mut r, path.to_str().unwrap()), want);
    // An SSM write (B8) does not get through.
    let e = r
        .kline()
        .unwrap()
        .write(&[0x80, 0x10, 0xF0, 5, 0xB8, 0, 0, 1, 2, 0]);
    assert!(matches!(e, Err(Error::Safety(_))));
}

/// The simulated TP2.0 engine: identity, codes and measuring blocks come back
/// from the file as from the channel.
#[test]
fn a_tp20_engine_read_replays() {
    use opentune_core::protocol::engine_tp20::{sim, DEFAULT_ID_OPTIONS};
    let read = |t: &mut dyn DiagTransport| {
        let mut r = EngineReader::start(t, Some(0x89), 500);
        assert_eq!(r.session_error, None);
        let id = r.identify(&DEFAULT_ID_OPTIONS);
        let groups: Vec<_> = [1, 3, 200].map(|g| r.group(g)).into();
        format!("{id:?} {:?} {groups:?}", r.dtcs())
    };
    let unit = Arc::new(Mutex::new(sim::SimEngine::default()));
    let ch = sim::open_sim_channel(sim::sim_bus(unit, Default::default()), 1000).unwrap();
    let mut cfg = config("x", 0x7E0, 0x7E8);
    cfg.options.insert("transport".into(), "tp20".into());
    cfg.options.insert("tp20_addr".into(), "0x01".into());
    let mut want = String::new();
    let dir = Dir::new("tp20");
    let path = dir.file("t.otrec");
    let slot = Slot::new();
    slot.set(Recorder::start(&path, "test", None).unwrap());
    let mut d = slot.wrap(Box::new(Fake::new(ch)));
    d.open(&cfg).unwrap();
    want.push_str(&read(d.diag().unwrap()));
    slot.take().unwrap().finish();
    cfg.options
        .insert("port".into(), path.to_str().unwrap().into());
    let mut r = open(&registry(None), "replay", &cfg);
    assert_eq!(read(r.diag().unwrap()), want);
    // The same address on another transport is another module.
    let e = ask(replay(&path, 0x7E0, 0x7E8).as_mut(), &[0x1A, 0x9B]).unwrap_err();
    assert!(e.to_string().contains("recorded: TP2.0"), "{e}");
}

#[test]
fn a_late_reply_is_kept_apart_from_the_answers() {
    struct Late(Vec<Vec<u8>>);
    impl DiagTransport for Late {
        fn request(&mut self, req: &[u8], t: u64) -> Result<Vec<u8>> {
            if req[1] == 0 {
                return Err(Error::Timeout(t));
            }
            self.0.push(vec![0x62, 0x00, 0x00, 0xAB]);
            self.0.push(vec![0x67, 0x01, 0xEE, 0xEE]);
            Yes.request(req, t)
        }
        fn take_late_replies(&mut self) -> Vec<Vec<u8>> {
            std::mem::take(&mut self.0)
        }
    }
    let dir = Dir::new("late");
    let path = dir.file("l.otrec");
    let slot = Slot::new();
    slot.set(Recorder::start(&path, "test", None).unwrap());
    let mut d = slot.wrap(Box::new(Fake::new(Late(Vec::new()))));
    d.open(&config("x", 0x7E0, 0x7E8)).unwrap();
    ask(d.as_mut(), &[0x22, 0x00, 0x00]).unwrap_err();
    ask(d.as_mut(), &[0x22, 0x01, 0x00]).unwrap();
    slot.take().unwrap().finish();
    let rec = Recording::load(&path).unwrap();
    assert_eq!(Info::of(&rec).late, 1);
    let text = rec.to_text();
    assert!(
        text.contains("620000AB") && !text.contains("EEEE"),
        "{text}"
    );
    // It answers nothing on replay: the request timed out, and does again.
    let mut r = replay(&path, 0x7E0, 0x7E8);
    let e = ask(r.as_mut(), &[0x22, 0x00, 0x00]).unwrap_err();
    assert!(matches!(e, Error::Timeout(_)), "{e}");
}

/// The bytes a real Golf sent on 2026-12-01, converted by hand from the saved
/// output of `obd engine`. The session start was not saved, so replay says so
/// instead of making it up; the reads work without it.
#[test]
fn the_golf_capture_replays_through_the_engine_reader() {
    let mut cfg = config(
        fixture("golf-edc16u34-idle.otrec").to_str().unwrap(),
        0x7E0,
        0x7E8,
    );
    cfg.options.insert("transport".into(), "tp20".into());
    cfg.options.insert("tp20_addr".into(), "0x01".into());
    let mut d = open(&registry(None), "replay", &cfg);
    let mut r = EngineReader::start(d.diag().unwrap(), Some(0x89), 500);
    let missing = r.session_error.clone().unwrap();
    assert!(missing.contains("not in this recording"), "{missing}");
    let id = r.identify(&[0x9B, 0x91, 0x97]);
    let i = id.identity.unwrap();
    assert_eq!(i.part_number, "03G906021PL");
    assert_eq!(i.sw_version, "1129");
    assert_eq!(id.errors.len(), 1, "the car refused 0x97");
    let g = r.group(1);
    assert_eq!(g.cells[0].value, Some(882.0));
    assert_eq!(g.cells[0].unit, "rpm");
    assert!(r.group(21).error.unwrap().contains("not in this recording"));
}

const VIN: &str = "WVWZZZ3CZAE512345";
const SERIAL: &str = "0052981734";

/// A car whose VIN and serial number turn up all over the place.
struct Private;
impl DiagTransport for Private {
    fn request(&mut self, req: &[u8], t: u64) -> Result<Vec<u8>> {
        let with = |head: &[u8], tail: &str| {
            let mut v = head.to_vec();
            v.extend(tail.as_bytes());
            Ok(v)
        };
        match req {
            // Before the VIN is read from its own field.
            [0x22, 0x01, 0x00] => with(&[0x62, 0x01, 0x00, 7], &format!("{VIN}{SERIAL}")),
            [0x22, 0x02, 0x00] => with(&[0x62, 0x02, 0x00], "AE512345"),
            [0x22, 0x03, 0x00] => with(&[0x62, 0x03, 0x00], "88123456789"),
            [0x22, 0xF1, 0x87] => with(&[0x62, 0xF1, 0x87], "3C8907115Q "),
            [0x22, 0xF1, 0x90] => with(&[0x62, 0xF1, 0x90], VIN),
            [0x22, 0xF1, 0x90, 0xF1, 0x8C] => {
                let mut v = with(&[0x62, 0xF1, 0x90], VIN)?;
                v.extend([0xF1, 0x8C]);
                v.extend(SERIAL.bytes());
                Ok(v)
            }
            [0x1A, 0x9B] => {
                let mut v = with(&[0x5A, 0x9B], "3C8907115Q  0040")?;
                v.extend([3, 0, 0, 0x47, 0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC]);
                v.extend(b"EDC17");
                Ok(v)
            }
            [0x09, 0x02] => {
                // In numbered parts, as on K-line.
                let mut v = vec![0x49, 0x02, 1, 0, 0, 0];
                v.extend(&VIN.as_bytes()[..1]);
                for (i, p) in VIN.as_bytes()[1..].chunks(4).enumerate() {
                    v.extend([0x49, 0x02, i as u8 + 2]);
                    v.extend(p);
                }
                Ok(v)
            }
            _ => Err(Error::Timeout(t)),
        }
    }
}

#[test]
fn sanitizing_replaces_the_vin_and_serials_everywhere_and_still_replays() {
    let dir = Dir::new("sanitize");
    let path = dir.file("p.otrec");
    let slot = Slot::new();
    slot.set(Recorder::start(&path, "test", None).unwrap());
    let mut d = RecordingInterface::new(Box::new(Fake::new(Private)), slot.clone());
    d.open(&config("x", 0x7E0, 0x7E8)).unwrap();
    let requests: &[&[u8]] = &[
        &[0x22, 0x01, 0x00],
        &[0x22, 0x02, 0x00],
        &[0x22, 0x03, 0x00],
        &[0x22, 0xF1, 0x87],
        &[0x22, 0xF1, 0x90, 0xF1, 0x8C],
        &[0x1A, 0x9B],
        &[0x09, 0x02],
        &[0x22, 0xF1, 0x90],
    ];
    let before: Vec<_> = requests.iter().map(|q| ask(&mut d, q).unwrap()).collect();
    d.read_memory(MemoryRegion::new(0, 32), &mut |_| {})
        .unwrap();
    slot.take().unwrap().finish();
    let mut rec = Recording::load(&path).unwrap();
    // The VIN on the bus: numbered broadcast frames, then an ISO-TP message.
    let v = VIN.as_bytes();
    let parts: [Vec<u8>; 6] = [
        [&[0, 0, 0, 0, 0][..], &v[..3]].concat(),
        [&[1][..], &v[3..10]].concat(),
        [&[2][..], &v[10..]].concat(),
        [&[0x10, 0x14, 0x62, 0xF1, 0x90][..], &v[..3]].concat(),
        [&[0x21][..], &v[3..10]].concat(),
        [&[0x22][..], &v[10..]].concat(),
    ];
    for (i, d) in parts.into_iter().enumerate() {
        rec.lines.push(Line::Record(Record::F(
            opentune_driver_replay::format::Frame {
                c: 9,
                i: if i < 3 { 0x65F } else { 0x7E8 },
                d,
                ..Default::default()
            },
        )));
    }
    let (clean, report) = sanitize(&rec);
    let whats: Vec<&str> = report.changes.iter().map(|c| c.what.as_str()).collect();
    assert_eq!(
        whats,
        ["VIN", "control unit serial number", "workshop code"],
        "{report:?}"
    );
    let vin = &report.changes[0];
    assert_eq!(vin.now, "WVWZZZ3CZA0000001");
    assert!(!vin.was.contains("512345") && vin.records >= 7, "{vin:?}");
    assert!(report.removed.iter().any(|r| r.contains("block read")));
    // Something nobody asked to replace is pointed out.
    assert_eq!(report.check, ["88123456789 (answer to 220300)"]);
    assert!(WARNING.contains("cannot promise"));

    // Nothing of the original is left, as text, as bytes or in pieces.
    let text = clean.to_text();
    let hex = |s: &str| s.bytes().map(|b| format!("{b:02X}")).collect::<String>();
    for secret in [VIN, "512345", SERIAL] {
        assert!(!text.contains(secret) && !text.contains(&hex(secret)));
    }
    assert!(!text.contains("123456789ABC"));
    assert!(clean.sanitized());
    assert_eq!(clean.headers().next().unwrap().started_unix_ms, 0);

    // It replays, with the same lengths and everything else unchanged.
    let out = dir.file("clean.otrec");
    std::fs::write(&out, &text).unwrap();
    let mut r = replay(&out, 0x7E0, 0x7E8);
    let after: Vec<_> = requests
        .iter()
        .map(|q| ask(r.as_mut(), q).unwrap())
        .collect();
    for (b, a) in before.iter().zip(&after) {
        assert_eq!(b.len(), a.len());
    }
    assert_eq!(before[3], after[3], "the part number stays");
    assert_eq!(after[7][3..], *b"WVWZZZ3CZA0000001");
    assert!(after[0][4..].starts_with(b"WVWZZZ3CZA0000001"));
    assert_eq!(&after[1][3..], b"A0000001".as_slice());
    // Cleaning it again changes nothing.
    let (again, report) = sanitize(&clean);
    assert_eq!(again.to_text(), text);
    assert!(report.changes.iter().all(|c| c.what != "VIN"), "{report:?}");
}

#[test]
fn sanitizing_sets_the_check_digit_and_kline_checksums() {
    // The documented example VIN with a valid check digit.
    let vin = "1M8GDM9AXKP042788";
    let mut packet = vec![0x80, 0xF0, 0x10, 18, 0xE8];
    packet.extend(vin.bytes());
    let sum = packet.iter().fold(0u8, |s, b| s.wrapping_add(*b));
    packet.push(sum);
    let rec = Recording {
        lines: vec![
            Line::Header(opentune_driver_replay::format::Header {
                opentune_recording: 1,
                ..Default::default()
            }),
            Line::Record(Record::Kline {
                t: 0,
                c: 1,
                w: vec![],
                r: packet,
                echo: false,
                d: 0,
            }),
            Line::Record(Record::Volt {
                t: 0,
                c: 1,
                mv: None,
                e: Some(Failure::Protocol(format!("unexpected {vin}"))),
            }),
        ],
        ..Recording::default()
    };
    let (clean, report) = sanitize(&rec);
    let now = report.changes[0].now.clone();
    let d = opentune_vin::decode_vin(&now).unwrap();
    assert_eq!(d.check_digit_valid, Some(true), "{now}");
    let Line::Record(Record::Kline { r, .. }) = &clean.lines[1] else {
        panic!()
    };
    assert_eq!(&r[5..22], now.as_bytes());
    let (sum, body) = r.split_last().unwrap();
    assert_eq!(*sum, body.iter().fold(0u8, |s, b| s.wrapping_add(*b)));
    assert!(clean.to_text().contains(&format!("unexpected {now}")));
}

/// Another tester's security access, seen in a bus capture.
#[test]
fn security_access_frames_are_left_out_of_a_capture() {
    use opentune_core::{CanMonitor, ListenOnly, TimedFrame};
    struct Bus(Vec<TimedFrame>);
    impl CanMonitor for Bus {
        fn start(&mut self, _: &MonitorOpts) -> Result<()> {
            Ok(())
        }
        fn next_frame(&mut self, _: u64) -> Result<Option<TimedFrame>> {
            Ok((!self.0.is_empty()).then(|| self.0.remove(0)))
        }
        fn stop(&mut self) -> Result<()> {
            Ok(())
        }
        fn wall_base_us(&self) -> u64 {
            0
        }
        fn listen_only(&self) -> ListenOnly {
            ListenOnly::Simulated
        }
    }
    struct Drv(Bus);
    impl Interface for Drv {
        fn info(&self) -> opentune_core::InterfaceInfo {
            Fake::new(Yes).info()
        }
        fn capabilities(&self) -> opentune_core::Capabilities {
            Default::default()
        }
        fn open(&mut self, _: &ConnectConfig) -> Result<()> {
            Ok(())
        }
        fn close(&mut self) -> Result<()> {
            Ok(())
        }
        fn read_ecu_id(&mut self) -> Result<opentune_core::EcuId> {
            Err(Error::NotConnected)
        }
        fn read_memory(
            &mut self,
            _: MemoryRegion,
            _: &mut dyn FnMut(opentune_core::Progress),
        ) -> Result<Vec<u8>> {
            Err(Error::NotConnected)
        }
        fn write_memory(
            &mut self,
            _: MemoryRegion,
            _: &[u8],
            _: &mut dyn FnMut(opentune_core::Progress),
        ) -> Result<()> {
            Err(Error::NotConnected)
        }
        fn can_monitor(&mut self) -> Option<&mut dyn CanMonitor> {
            Some(&mut self.0)
        }
    }
    let secret = 0xEE;
    let bus: &[(u32, &[u8])] = &[
        (0x280, &[1, 0x27, 0x27, 0x27]), // engine broadcast: not diagnostics
        (0x7E0, &[2, 0x27, 0x01]),
        (
            0x7E8,
            &[0x10, 12, 0x67, 0x01, secret, secret, secret, secret],
        ),
        (0x7E0, &[0x30, 0, 0]),
        (
            0x7E8,
            &[0x21, secret, secret, secret, secret, secret, secret],
        ),
        (0x7E8, &[3, 0x7F, 0x22, 0x31]),
        (0x201, &[0, 0xD0, 0x00, 0x03, 0x40, 0x07, 1]), // TP2.0 channel set up
        (0x740, &[0x10, 0, 2, 0x27, 0x03]),
        (0x300, &[0xB1]),
        (0x300, &[0x20, 0, 8, 0x67, 0x03, secret, secret, secret]),
        (0x300, &[0x11, secret, secret, secret]),
        (0x740, &[0x11, 0, 2, 0x21, 0x01]),
    ];
    let frames = bus
        .iter()
        .enumerate()
        .map(|(i, (id, d))| TimedFrame::classic(i as u64, *id, false, d.to_vec()))
        .collect();
    let dir = Dir::new("guard");
    let path = dir.file("g.otrec");
    let slot = Slot::new();
    slot.set(Recorder::start(&path, "test", None).unwrap());
    let mut d = slot.wrap(Box::new(Drv(Bus(frames))));
    let mon = d.can_monitor().unwrap();
    mon.start(&MonitorOpts::default()).unwrap();
    let mut seen = 0;
    while mon.next_frame(1).unwrap().is_some() {
        seen += 1;
    }
    assert_eq!(seen, bus.len(), "the app still sees every frame");
    slot.take().unwrap().finish();
    let rec = Recording::load(&path).unwrap();
    let kept: Vec<u64> = rec
        .records()
        .filter_map(|(_, r)| match r {
            Record::F(f) => Some(f.t),
            _ => None,
        })
        .collect();
    assert_eq!(kept, [0, 3, 5, 6, 8, 11]);
    assert!(!rec.to_text().contains("EE"));
}
