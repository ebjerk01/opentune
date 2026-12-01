//! `opentune obd pids|supported|read`: generic OBD-II mode-01 live data over
//! [`opentune_core::obd`]; `opentune obd readiness|freeze|info|dtcs`: the
//! inspection data of [`opentune_core::obd::inspect`]. Driver `obdsim` uses the
//! built-in simulated vehicle (engine on 7E0, transmission on 7E1).
use anyhow::{anyhow, bail, Result};
use clap::{Args, Subcommand};
use opentune_core::obd::inspect::{
    inspect, obd_ecu_label, CvnStatus, DtcEntry, Inspection, MonitorState, Sections, OBD_ECU_IDS,
};
use opentune_core::obd::{
    self,
    sim::{SimEcu, SimVehicle},
    ObdSession, ObdValue,
};
use opentune_core::resilient::{LinkEvent, LogJob};
use opentune_core::{ConnectConfig, RawDiag, Registry};
use std::io::Write;

#[derive(Subcommand)]
pub enum ObdAction {
    /// Print the mode-01 channel table (offline).
    Pids {
        /// Emit JSON instead of a text table.
        #[arg(long)]
        json: bool,
    },
    /// Discover the ECU's supported PIDs and read the VIN.
    Supported(ObdConn),
    /// Poll PIDs and print decoded values, or record them to a Live-log CSV
    /// (`--out`, the desktop Dashboard recording layout). `--rounds 0` runs
    /// until Ctrl-C or `--duration`; `--reconnect` re-opens a dropped adapter.
    Read {
        #[command(flatten)]
        conn: ObdConn,
        /// Polls, duration, Ctrl-C and reconnect behaviour.
        #[command(flatten)]
        run: crate::livelog::RunArgs,
        /// Emit one JSON readout per poll.
        #[arg(long)]
        json: bool,
        /// Record to this Live-log CSV (`ts,param_id,name,raw,value,units,
        /// note,text`; the Log viewer opens it) instead of printing.
        #[arg(long, value_name = "CSV")]
        out: Option<std::path::PathBuf>,
        /// Datalogging triggers on the --out CSV (`--trigger`, `--split`).
        #[command(flatten)]
        trigger: crate::livelog::TriggerArgs,
        /// Hex PIDs (e.g. `0C 05 78`). Default: every supported table PID.
        pids: Vec<String>,
    },
    /// Readiness monitors (mode 01 PID 01 + 41): MIL, stored-DTC count and
    /// each monitor's complete / incomplete / not-supported state.
    Readiness(InspectArgs),
    /// Freeze frame (mode 02): the DTC that stored it and the values then.
    Freeze {
        #[command(flatten)]
        args: InspectArgs,
        /// Freeze frame number (SAE J1979 defines frame 0).
        #[arg(long, default_value_t = 0)]
        frame: u8,
    },
    /// Vehicle information (mode 09): VIN, calibration IDs, CVNs, ECU name.
    Info(InspectArgs),
    /// Stored (mode 03), pending (07) and permanent (0A) DTCs.
    Dtcs(InspectArgs),
    /// Engine over **VW TP2.0 / KWP2000** (logical address 0x01): identity,
    /// stored trouble codes and measuring blocks, for VAG EDC16-era engines
    /// that do not answer ISO15765/UDS. Read-only. `--sim` runs the built-in
    /// simulated engine.
    Engine(EngineArgs),
}

/// `obd engine`: the VW TP2.0 / KWP2000 engine read (address 0x01).
#[derive(Args)]
pub struct EngineArgs {
    /// Driver id: the OpenPort 2.0 (openport2) or a raw-CAN adapter that opens
    /// VW TP2.0 (socketcan, slcan, gsusb). The ELM327 drivers are refused.
    #[arg(long, required_unless_present = "sim")]
    driver: Option<String>,
    /// Run against the built-in simulated engine (synthetic data).
    #[arg(long, conflicts_with = "driver")]
    sim: bool,
    /// Serial device (openport2) or CAN interface (socketcan, gsusb).
    #[arg(long, value_name = "PORT")]
    port: Option<String>,
    /// Serial baud of the adapter link.
    #[arg(long, value_name = "BAUD")]
    baud: Option<String>,
    /// Vehicle bus (driver option `bus`).
    #[arg(long, value_name = "BUS")]
    bus: Option<String>,
    /// Extra driver option, e.g. `--opt tp20_keepalive_ms=500` (repeatable).
    /// `transport=tp20` and `tp20_addr=0x01` are implied.
    #[arg(long = "opt", value_name = "KEY=VALUE")]
    opts: Vec<String>,
    /// KWP2000 session started first (default 0x89; `none` skips it).
    #[arg(long, default_value = "0x89")]
    session: String,
    /// Per-request timeout for the short reads (trouble codes, groups).
    #[arg(long, default_value_t = 2000)]
    timeout_ms: u64,
    /// Per-request timeout for the identification read (the large 1A 9B
    /// telegram needs longer than the short group reads).
    #[arg(long, default_value_t = 5000)]
    id_timeout_ms: u64,
    /// Measuring groups, comma separated (default 1,2,3).
    #[arg(long)]
    groups: Option<String>,
    /// Directory of engine measuring-block label definitions
    /// (`enginedefs/*.json`). The profile whose part numbers match the engine's
    /// reported part number names each decoded cell.
    #[arg(long, default_value = "enginedefs")]
    enginedefs: std::path::PathBuf,
    /// Skip reading stored trouble codes.
    #[arg(long)]
    no_dtcs: bool,
    /// JSON output.
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
pub struct InspectArgs {
    #[command(flatten)]
    conn: ObdConn,
    /// Ask every OBD ECU address (7E0..7E7) instead of the engine (7E0) only;
    /// silent addresses are skipped. Re-opens the adapter per address.
    #[arg(long)]
    all_ecus: bool,
    /// Emit JSON: an object with one `ecus` entry per module.
    #[arg(long)]
    json: bool,
    /// Extra CALID→stock-CVN reference file (TSV `CALID<TAB>CVN<TAB>PROVENANCE`,
    /// the `opentune-cvnref` schema) layered on the built-in table, so the
    /// stock-vs-modified verdict can use your own verified stock reads
    /// (`obd info` only).
    #[arg(long, value_name = "FILE")]
    cvn_ref: Option<std::path::PathBuf>,
}

#[derive(Args)]
pub struct ObdConn {
    /// Driver id (see `drivers`), or `obdsim` for the simulated ECU.
    #[arg(long, default_value = "elm327obd")]
    driver: String,
    /// Serial port (also `OPENTUNE_PORT`).
    #[arg(long)]
    port: Option<String>,
    /// Serial baud (also `OPENTUNE_BAUD`).
    #[arg(long)]
    baud: Option<String>,
    /// CAN bus for switched ELM327s: `hs` or `ms`.
    #[arg(long)]
    bus: Option<String>,
    /// Per-request timeout, milliseconds.
    #[arg(long, default_value_t = 1000)]
    timeout_ms: u64,
    /// K-line: the ECU's one-byte address, hex (e.g. `01`), in place of the
    /// OBD CAN request id (`--driver openport2 --bus kline`).
    #[arg(long, value_name = "HEX")]
    tx_id: Option<String>,
    /// Extra driver option, e.g. `--opt init=5baud --opt init_addr=33`
    /// (repeatable; see docs/DRIVERS.md).
    #[arg(long = "opt", value_name = "KEY=VALUE")]
    opts: Vec<String>,
}

fn with_diag<T>(
    reg: &Registry,
    conn: &ObdConn,
    f: impl FnOnce(&mut dyn RawDiag) -> Result<T>,
) -> Result<T> {
    if conn.driver == "obdsim" {
        return f(&mut SimEcu::demo(0));
    }
    with_diag_at(reg, conn, OBD_ECU_IDS[0], f)
}

/// Open `conn`'s driver bound to the module `(tx, rx)` and run `f` on it.
fn with_diag_at<T>(
    reg: &Registry,
    conn: &ObdConn,
    (tx, rx): (u32, u32),
    f: impl FnOnce(&mut dyn RawDiag) -> Result<T>,
) -> Result<T> {
    let mut drv = open_at(reg, conn, (tx, rx))?;
    let t = drv
        .diag()
        .ok_or_else(|| anyhow!("driver '{}' has no diagnostic transport", conn.driver))?;
    f(&mut opentune_core::CoreDiag::new(t, conn.timeout_ms))
}

/// Make and open `conn`'s driver bound to the module `(tx, rx)`.
fn open_at(
    reg: &Registry,
    conn: &ObdConn,
    (tx, rx): (u32, u32),
) -> Result<Box<dyn opentune_core::Interface>> {
    let mut drv = reg
        .make(&conn.driver)
        .ok_or_else(|| anyhow!("unknown driver '{}'", conn.driver))?;
    let tx = match conn
        .tx_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(s) => {
            let h = s
                .strip_prefix("0x")
                .or_else(|| s.strip_prefix("0X"))
                .unwrap_or(s);
            u32::from_str_radix(h, 16).map_err(|_| anyhow!("--tx-id '{s}': not hex"))?
        }
        None => tx,
    };
    let mut cfg = ConnectConfig {
        tx_id: tx,
        rx_id: rx,
        ..ConnectConfig::default()
    };
    for raw in &conn.opts {
        let (k, v) = raw
            .split_once('=')
            .ok_or_else(|| anyhow!("--opt '{raw}': expected KEY=VALUE"))?;
        let k = k.trim();
        if k.is_empty() || ["port", "baud", "bus", "tx_id", "rx_id"].contains(&k) {
            anyhow::bail!("--opt '{raw}': use the dedicated flag (or a non-empty name)");
        }
        cfg.options.insert(k.to_owned(), v.trim().to_owned());
    }
    let env = |k: &str| std::env::var(k).ok();
    for (opt, val) in [
        ("port", conn.port.clone().or_else(|| env("OPENTUNE_PORT"))),
        ("baud", conn.baud.clone().or_else(|| env("OPENTUNE_BAUD"))),
        ("bus", conn.bus.clone()),
    ] {
        if let Some(v) = val.filter(|v| !v.trim().is_empty()) {
            cfg.options.insert(opt.into(), v);
        }
    }
    drv.open(&cfg)
        .map_err(|e| anyhow!("open {}: {e}", conn.driver))?;
    Ok(drv)
}

/// Inspect the engine, or every OBD address with `--all-ecus` (keeping only
/// those that answered). Returns `(tx, rx, inspection)` per module.
fn inspect_ecus(
    reg: &Registry,
    args: &InspectArgs,
    sections: Sections,
    frame: u8,
) -> Result<Vec<(u32, u32, Inspection)>> {
    let addrs: Vec<(u32, u32)> = if args.all_ecus {
        OBD_ECU_IDS.to_vec()
    } else {
        vec![OBD_ECU_IDS[0]]
    };
    let mut out = Vec::new();
    let mut sim = (args.conn.driver == "obdsim").then(|| SimVehicle::demo(0));
    for (tx, rx) in addrs {
        let insp = match sim.as_mut() {
            Some(v) => match v.ecus.get_mut(&tx) {
                Some(ecu) => inspect(ecu, sections, frame),
                None => {
                    let mut silent = |_: &[u8]| -> std::result::Result<Vec<u8>, String> {
                        Err("NO DATA".into())
                    };
                    inspect(&mut silent, sections, frame)
                }
            },
            None => {
                match with_diag_at(reg, &args.conn, (tx, rx), |d| {
                    Ok(inspect(d, sections, frame))
                }) {
                    Ok(i) => i,
                    Err(e) if !args.all_ecus => return Err(e),
                    Err(e) => {
                        let mut i = Inspection::default();
                        i.errors.insert("module".into(), e.to_string());
                        i
                    }
                }
            }
        };
        out.push((tx, rx, insp));
    }
    if args.all_ecus {
        out.retain(|(_, _, i)| i.responded);
    }
    // Optional user reference file: re-resolve every CALID/CVN verdict against
    // the built-in table plus the owner's own verified stock reads.
    if let Some(path) = &args.cvn_ref {
        let text = std::fs::read_to_string(path)
            .map_err(|e| anyhow!("reading --cvn-ref {}: {e}", path.display()))?;
        let mut reference = opentune_cvnref::Reference::with_builtin();
        reference.extend_from_tsv(&text);
        for (_, _, i) in &mut out {
            if let Some(info) = &mut i.info {
                info.cvn_status = info
                    .calids
                    .iter()
                    .enumerate()
                    .map(|(k, calid)| {
                        let cvn = info.cvns.get(k).map(String::as_str).unwrap_or("");
                        CvnStatus::from(reference.verdict(calid, cvn))
                    })
                    .collect();
            }
        }
    }
    Ok(out)
}

fn ecus_json(ecus: &[(u32, u32, Inspection)]) -> Result<serde_json::Value> {
    let mut list = Vec::new();
    for (tx, rx, i) in ecus {
        let mut v = serde_json::to_value(i)?;
        v["tx"] = format!("{tx:03X}").into();
        v["rx"] = format!("{rx:03X}").into();
        v["label"] = obd_ecu_label(*tx).into();
        list.push(v);
    }
    Ok(serde_json::json!({ "ecus": list }))
}

/// A value with at most 2 decimals, trailing zeros dropped.
fn num(v: f64) -> String {
    let s = format!("{v:.2}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" {
        "0".into()
    } else {
        s.into()
    }
}

fn fmt_value(v: &ObdValue) -> String {
    match v {
        ObdValue::Scalar(x) => num(*x),
        ObdValue::Array(a) => a
            .iter()
            .map(|x| x.map(num).unwrap_or_else(|| "-".into()))
            .collect::<Vec<_>>()
            .join(" / "),
    }
}

fn state_text(s: MonitorState, cycle: bool) -> &'static str {
    match s {
        MonitorState::Complete => "complete",
        MonitorState::Incomplete => "INCOMPLETE",
        MonitorState::NotSupported if cycle => "disabled",
        MonitorState::NotSupported => "not supported",
    }
}

fn print_dtc_list(title: &str, list: &[DtcEntry], err: Option<&String>) {
    match err {
        Some(e) => println!("{title}: not available ({e})"),
        None if list.is_empty() => println!("{title}: none"),
        None => {
            println!("{title}: {}", list.len());
            for d in list {
                println!("  {}  {}", d.code, d.description);
            }
        }
    }
}

fn print_inspection(i: &Inspection) {
    if !i.responded {
        println!(
            "no response ({})",
            i.errors
                .get("module")
                .map(String::as_str)
                .unwrap_or("module silent")
        );
        return;
    }
    for key in ["readiness", "freeze"] {
        if let Some(e) = i.errors.get(key) {
            println!("{key}: {e}");
        }
    }
    if let Some(r) = &i.readiness {
        let s = &r.status;
        println!(
            "MIL          : {}",
            if s.mil {
                "ON (check-engine lamp lit)"
            } else {
                "off"
            }
        );
        println!("Stored DTCs  : {}", s.dtc_count);
        println!(
            "Ignition     : {}",
            serde_json::to_value(s.ignition)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default()
        );
        println!("{:<38} {:<15} This drive cycle", "Monitor", "Since clear");
        for (k, m) in s.monitors.iter().enumerate() {
            let cyc = r
                .this_cycle
                .as_ref()
                .and_then(|c| c.monitors.get(k))
                .map(|c| state_text(c.state, true))
                .unwrap_or("-");
            let name = if m.continuous {
                format!("{} (continuous)", m.name)
            } else {
                m.name.to_string()
            };
            println!("{name:<38} {:<15} {cyc}", state_text(m.state, false));
        }
        let inc: Vec<&str> = s.incomplete().map(|m| m.name).collect();
        if inc.is_empty() {
            println!("All supported monitors complete.");
        } else {
            println!("Not ready: {}", inc.join(", "));
        }
    }
    if let Some(d) = &i.dtcs {
        print_dtc_list("Stored (03)", &d.stored, d.errors.get("stored"));
        print_dtc_list("Pending (07)", &d.pending, d.errors.get("pending"));
        print_dtc_list("Permanent (0A)", &d.permanent, d.errors.get("permanent"));
    }
    if let Some(f) = &i.freeze_frame {
        if !f.stored {
            println!("Freeze frame {}: none stored", f.frame);
        } else {
            match &f.dtc {
                Some(d) => println!(
                    "Freeze frame {} stored by {}  {}",
                    f.frame, d.code, d.description
                ),
                None => println!("Freeze frame {} (trigger DTC not reported)", f.frame),
            }
            for v in &f.values {
                let val = match (&v.value, &v.error) {
                    (Some(x), _) => format!("{} {}", fmt_value(x), v.unit),
                    (None, Some(e)) => format!("- ({e})"),
                    (None, None) => format!("raw {}", v.raw),
                };
                println!("  {:02X} {:<38} {}", v.pid, v.name, val.trim_end());
            }
            for (k, e) in &f.errors {
                println!("  {k}: {e}");
            }
        }
    }
    if let Some(info) = &i.info {
        println!("VIN          : {}", info.vin.as_deref().unwrap_or("-"));
        println!("ECU name     : {}", info.ecu_name.as_deref().unwrap_or("-"));
        let n = info.calids.len().max(info.cvns.len());
        if n == 0 {
            println!("Calibration  : -");
        }
        for k in 0..n {
            let verdict = match info.cvn_status.get(k) {
                Some(CvnStatus::Stock) => "matches stock",
                Some(CvnStatus::Modified { .. }) => "DIFFERS -> modified",
                Some(CvnStatus::Unknown) | None => "no stock reference",
            };
            println!(
                "CALID {}      : {:<18} CVN {:<10}  [{}]",
                k + 1,
                info.calids.get(k).map(String::as_str).unwrap_or("-"),
                info.cvns.get(k).map(String::as_str).unwrap_or("-"),
                verdict,
            );
            if let Some(CvnStatus::Modified { known_stock }) = info.cvn_status.get(k) {
                if !known_stock.is_empty() {
                    println!(
                        "               known-stock CVN(s): {}",
                        known_stock.join(", ")
                    );
                }
            }
        }
        if !info.cvns.is_empty() {
            let have_ref = info
                .cvn_status
                .iter()
                .any(|s| !matches!(s, CvnStatus::Unknown));
            if have_ref {
                println!(
                    "(Verdict is against the community CALID->stock-CVN reference; \"no stock reference\" means the CALID is not in it, not that the calibration is stock.)"
                );
            } else {
                println!(
                    "(No stock reference for these CALIDs, so stock-vs-modified is unknown. A CVN that differs from the stock value for its CALID means the calibration was modified; populate opentune-cvnref or pass --cvn-ref to make the call.)"
                );
            }
        }
        for (k, e) in &info.errors {
            println!("{k}: {e}");
        }
    }
}

fn run_inspect(reg: &Registry, args: &InspectArgs, sections: Sections, frame: u8) -> Result<()> {
    let ecus = inspect_ecus(reg, args, sections, frame)?;
    if args.json {
        println!("{}", serde_json::to_string_pretty(&ecus_json(&ecus)?)?);
        return Ok(());
    }
    if ecus.is_empty() {
        println!("No OBD module answered.");
    }
    for (n, (tx, rx, i)) in ecus.iter().enumerate() {
        if n > 0 {
            println!();
        }
        println!("== ECU {tx:03X}/{rx:03X} ({}) ==", obd_ecu_label(*tx));
        print_inspection(i);
    }
    Ok(())
}

fn only(f: impl FnOnce(&mut Sections)) -> Sections {
    let mut s = Sections {
        readiness: false,
        dtcs: false,
        freeze: false,
        info: false,
    };
    f(&mut s);
    s
}

fn parse_pid(s: &str) -> Result<u8> {
    let t = s.trim().trim_start_matches("0x").trim_start_matches("0X");
    u8::from_str_radix(t, 16).map_err(|_| anyhow!("bad PID '{s}' (expected hex)"))
}

/// Where `obd read` puts each poll.
enum ReadOut<W: std::io::Write> {
    /// Live-log CSV rows (and link marker rows).
    Csv(W),
    /// One JSON readout per line on stdout.
    Json,
    /// The text listing on stdout.
    Text { blank_between: bool },
}

/// `obd read` as a [`LogJob`]: one [`ObdSession::read`] per round.
struct ObdJob<W: std::io::Write> {
    session: ObdSession,
    pids: Vec<u8>,
    /// `pids` came from discovery (re-run after a reopen).
    discovered: bool,
    out: ReadOut<W>,
}

impl<W: std::io::Write> LogJob for ObdJob<W> {
    fn round(&mut self, d: &mut dyn RawDiag, round: u64, ts: u64) -> std::io::Result<()> {
        let ro = self.session.read(d, &self.pids);
        match &mut self.out {
            ReadOut::Csv(w) => {
                for line in obd::live_log_lines(ts, &ro) {
                    writeln!(w, "{line}")?;
                }
            }
            ReadOut::Json => println!("{}", serde_json::to_string(&ro)?),
            ReadOut::Text { blank_between } => {
                if *blank_between && round > 0 {
                    println!();
                }
                print_readout(&ro);
            }
        }
        Ok(())
    }

    fn event(&mut self, ev: &LinkEvent, _round: u64, ts: u64) -> std::io::Result<()> {
        if let ReadOut::Csv(w) = &mut self.out {
            {
                let line = obd::live_log_line(
                    ts,
                    opentune_definitions::logdef::LINK_PARAM_ID,
                    "Link status",
                    "",
                    "",
                    "",
                    &ev.describe(),
                    ev.state(),
                );
                writeln!(w, "{line}")?;
                w.flush()?;
            }
        }
        eprintln!("link: {}", ev.describe());
        Ok(())
    }

    fn reopened(&mut self, d: &mut dyn RawDiag) {
        // A new connection: forget what the old one taught (it may have died
        // mid-learning) and refresh the support bitmaps.
        self.session = ObdSession::new();
        if self.discovered {
            let _ = self.session.discover(d);
        }
    }

    fn stop(&mut self, _d: &mut dyn RawDiag) {}
}

fn print_readout(ro: &obd::Readout) {
    for (key, v) in &ro.values {
        let unit = obd::channel(key).map(|c| c.unit).unwrap_or("");
        match v {
            Some(v) => println!(
                "{key:<24} {} {unit}",
                serde_json::to_string(v).unwrap_or_default()
            ),
            None => println!(
                "{key:<24} -  ({})",
                ro.errors.get(key).map(String::as_str).unwrap_or("no value")
            ),
        }
    }
    for (key, e) in ro
        .errors
        .iter()
        .filter(|(k, _)| !ro.values.contains_key(*k))
    {
        println!("{key:<24} -  ({e})");
    }
}

/// A fresh link to the engine ECU for `obd read` (the simulated ECU for
/// `obdsim`): an owning transport, so a reopen can replace it.
fn open_read_link(reg: &Registry, conn: &ObdConn) -> Result<Box<dyn RawDiag>> {
    if conn.driver == "obdsim" {
        return Ok(Box::new(SimEcu::demo(0)));
    }
    let drv = open_at(reg, conn, OBD_ECU_IDS[0])?;
    let d = opentune_core::InterfaceDiag::new(drv, conn.timeout_ms)
        .map_err(|_| anyhow!("driver '{}' has no diagnostic transport", conn.driver))?;
    Ok(Box::new(d))
}

/// `obd read`: poll on the resilient loop (rounds / duration / Ctrl-C,
/// optional reconnect), printing or recording a Live-log CSV.
fn run_read(
    reg: &Registry,
    conn: &ObdConn,
    run: &crate::livelog::RunArgs,
    json: bool,
    out: Option<&std::path::Path>,
    trigger: &crate::livelog::TriggerArgs,
    mut pids: Vec<u8>,
) -> Result<()> {
    use opentune_core::resilient::{run_resilient, RunOptions, SystemClock};
    let limits = run.limits()?;
    let policy = run.policy()?;
    let triggers = trigger.load()?;
    if triggers.is_some() && out.is_none() {
        return Err(anyhow!(
            "--trigger applies to the recorded CSV: add --out <file.csv>"
        ));
    }
    let split = trigger.split || triggers.as_ref().is_some_and(|t| t.splits());
    let mut link = open_read_link(reg, conn)?;
    let mut session = ObdSession::new();
    let discovered = pids.is_empty();
    if discovered {
        let set = session
            .discover(link.as_mut())
            .map_err(|e| anyhow!("{e}"))?;
        pids = set
            .into_iter()
            .filter(|&p| obd::channels_for_pid(p).next().is_some())
            .collect();
    }
    if let Some(set) = &triggers {
        let keys: Vec<&str> = pids
            .iter()
            .flat_map(|&p| obd::channels_for_pid(p))
            .map(|c| c.key)
            .collect();
        crate::livelog::warn_missing_channels(set, &keys);
    }
    let out_w = match out {
        Some(p) => {
            let mut w = crate::livelog::CsvOut::open(Some(p), triggers, split)?;
            writeln!(w, "{}", obd::LIVE_LOG_HEADER)?;
            ReadOut::Csv(w)
        }
        None if json => ReadOut::Json,
        None => ReadOut::Text {
            blank_between: run.rounds != 1,
        },
    };
    let mut job = ObdJob {
        session,
        pids,
        discovered,
        out: out_w,
    };
    if run.open_ended() {
        eprintln!("polling until Ctrl-C");
    }
    let stop = crate::livelog::ctrlc_flag();
    let clock = SystemClock::new();
    let opts = RunOptions {
        limits,
        policy,
        stop: Some(&stop),
        clock: &clock,
    };
    let mut reopen = || -> std::result::Result<Box<dyn RawDiag>, String> {
        eprintln!("link: re-opening driver '{}'", conn.driver);
        open_read_link(reg, conn).map_err(|e| format!("{e:#}"))
    };
    let report = run_resilient(&mut job, link, &mut reopen, &opts)?;
    let npids = job.pids.len();
    let triggered = match job.out {
        ReadOut::Csv(w) => w.finish()?,
        _ => None,
    };
    if let Some(line) = crate::livelog::link_summary(&report) {
        eprintln!("{line}");
    }
    if let Some(o) = &triggered {
        for line in crate::livelog::trigger_summary(o) {
            eprintln!("{line}");
        }
    }
    if let Some(p) = out {
        match &triggered {
            Some(o) if split => eprintln!(
                "Recorded {} poll(s) of {npids} PID(s); {} window file(s) next to {}",
                report.rounds,
                o.files.len(),
                p.display()
            ),
            _ => eprintln!(
                "Recorded {} poll(s) of {npids} PID(s) to {}",
                report.rounds,
                p.display()
            ),
        }
    }
    Ok(())
}

fn parse_engine_session(s: &str) -> Result<Option<u8>> {
    if s.eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    let t = s.trim();
    let r = match t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        Some(h) => u8::from_str_radix(h, 16),
        None => t.parse::<u8>(),
    };
    r.map(Some)
        .map_err(|_| anyhow!("--session '{s}': not a byte (0x hex or decimal, or 'none')"))
}

fn parse_engine_groups(s: Option<&str>) -> Result<Vec<u8>> {
    let Some(s) = s else {
        return Ok(vec![1, 2, 3]);
    };
    s.split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(|t| {
            t.parse::<u8>()
                .map_err(|_| anyhow!("invalid measuring group '{t}' (1..=255)"))
        })
        .collect()
}

/// The driver connection for a real engine read: the adapter flags plus the
/// implied TP2.0 options (`transport=tp20`, `tp20_addr=0x01`).
fn engine_config(a: &EngineArgs, driver: &str) -> Result<ConnectConfig> {
    let conn = crate::cli::ConnectArgs {
        driver: driver.to_string(),
        file: None,
        base: "0x0".into(),
        seedkey: None,
        port: a.port.clone(),
        baud: a.baud.clone(),
        bus: a.bus.clone(),
        tx_id: None,
        rx_id: None,
        opts: a.opts.clone(),
    };
    opentune_core::protocol::engine_tp20::engine_connect_config(conn.config()?)
        .map_err(|e| anyhow!(e))
}

/// The outcome of one engine read: session note, identity, trouble codes and
/// measuring groups.
type EngineOutcome = (
    Option<String>,
    opentune_core::protocol::engine_tp20::IdentifyReport,
    std::result::Result<Vec<opentune_core::protocol::engine_tp20::EngineDtc>, String>,
    Vec<opentune_core::protocol::engine_tp20::MeasuringGroup>,
);

/// `obd engine`: identify + trouble codes + measuring blocks over VW TP2.0 /
/// KWP2000 at the engine address 0x01. Mirrors the DSG/Haldex reads: a real
/// TP2.0 channel to the unit (or the simulator with `--sim`).
fn engine(reg: &Registry, a: &EngineArgs) -> Result<()> {
    use opentune_core::protocol::diag::DiagTransport;
    use opentune_core::protocol::engine_tp20::{self, sim, EngineReader};

    let session = parse_engine_session(&a.session)?;
    let groups = parse_engine_groups(a.groups.as_deref())?;

    // Measuring-block label definitions: the profile whose part numbers match
    // the reported engine part number names each decoded cell (data-driven,
    // like the DSG groups). A missing directory just means no labels.
    let engine_defs = opentune_core::enginedef::load_dir(&a.enginedefs).unwrap_or_default();

    let run_reader = |t: &mut dyn DiagTransport| -> EngineOutcome {
        let mut r = EngineReader::start(t, session, a.id_timeout_ms);
        let rep = r.identify(&engine_tp20::DEFAULT_ID_OPTIONS);
        r.set_timeout_ms(a.timeout_ms);
        let dtcs = if a.no_dtcs { Ok(Vec::new()) } else { r.dtcs() };
        let gs = groups.iter().map(|&g| r.group(g)).collect();
        (r.session_error, rep, dtcs, gs)
    };

    let (session_error, rep, dtcs, gs) = if a.sim {
        let unit = std::sync::Arc::new(std::sync::Mutex::new(sim::SimEngine::default()));
        let ecu = sim::sim_bus(
            unit,
            opentune_core::protocol::tp20sim::Tp20EcuConfig::default(),
        );
        let mut ch =
            sim::open_sim_channel(ecu, 1000).map_err(|e| anyhow!("open simulated channel: {e}"))?;
        let out = run_reader(&mut ch);
        ch.close();
        out
    } else {
        let driver = a
            .driver
            .as_deref()
            .ok_or_else(|| anyhow!("--driver or --sim is required"))?;
        if let Some(why) = engine_tp20::tp20_refusal(driver) {
            bail!("{why} Use `--sim` to see the read.");
        }
        let cfg = engine_config(a, driver)?;
        let mut drv = reg
            .make(driver)
            .ok_or_else(|| anyhow!("unknown driver '{driver}'"))?;
        if !drv.capabilities().vwtp20 {
            bail!("driver '{driver}' does not report VW TP2.0 support in this build");
        }
        drv.open(&cfg).map_err(|e| anyhow!("open {driver}: {e}"))?;
        let out = {
            let t = drv
                .diag()
                .ok_or_else(|| anyhow!("driver '{driver}' exposes no diagnostic transport"))?;
            run_reader(t)
        };
        let _ = drv.close();
        out
    };

    let part = rep
        .identity
        .as_ref()
        .map(|i| i.part_number.as_str())
        .unwrap_or("");
    let matched = opentune_core::enginedef::match_def(&engine_defs, part);

    if a.json {
        let groups_json: Vec<serde_json::Value> = gs
            .iter()
            .map(|g| {
                let cells: Vec<serde_json::Value> = g
                    .cells
                    .iter()
                    .enumerate()
                    .map(|(i, c)| {
                        let mut v = serde_json::to_value(c).unwrap_or_default();
                        v["cell"] = i.into();
                        if let Some(l) = matched.and_then(|d| d.label(g.group, i as u8)) {
                            v["label"] = l.name.clone().into();
                            if !l.unit.is_empty() {
                                v["label_unit"] = l.unit.clone().into();
                            }
                        }
                        v
                    })
                    .collect();
                serde_json::json!({
                    "group": g.group,
                    "cells": cells,
                    "raw_hex": g.raw_hex,
                    "error": g.error,
                })
            })
            .collect();
        let v = serde_json::json!({
            "simulated": a.sim,
            "session_error": session_error,
            "identify": rep,
            "dtcs": dtcs.as_ref().ok(),
            "dtcs_error": dtcs.as_ref().err(),
            "measuring_block_profile": matched.map(|d| d.id.clone()),
            "profile_tier": matched.map(|d| d.tier.clone()),
            "groups": groups_json,
        });
        println!("{}", serde_json::to_string_pretty(&v)?);
    } else {
        if a.sim {
            println!("(simulated engine responder: synthetic data)");
        }
        if let Some(e) = &session_error {
            println!("session: {e} (continuing)");
        }
        if let Some(i) = &rep.identity {
            println!("part number  {}", i.part_number);
            println!("software     {}", i.sw_version);
            println!("component    {}", i.component);
            if let Some(h) = &i.hardware_number {
                println!("hardware     {h}");
            }
            if let Some(n) = &i.system_name {
                println!("system name  {n}");
            }
            if !i.coding_hex.is_empty() {
                println!("coding       {} (unverified split)", i.coding_hex);
            }
        }
        for e in &rep.errors {
            println!("  1A {:02X}: not available ({})", e.option, e.error);
        }
        match &dtcs {
            Ok(d) if d.is_empty() => println!("trouble codes: none stored"),
            Ok(d) => {
                println!("trouble codes: {}", d.len());
                for x in d {
                    println!("  {:05}  status 0x{:02X}", x.vag_number, x.status);
                }
            }
            Err(e) => println!("trouble codes: read failed: {e}"),
        }
        match matched {
            Some(d) => {
                let tier = if d.tier.is_empty() {
                    String::new()
                } else {
                    format!(" [{}]", d.tier)
                };
                println!("measuring-block profile: {}{tier}", d.id);
            }
            None if !engine_defs.is_empty() && !part.is_empty() => {
                println!("measuring-block profile: none matched part number {part}");
            }
            None => {}
        }
        for g in &gs {
            if let Some(e) = &g.error {
                println!("group {:3}: {e}", g.group);
                continue;
            }
            println!("group {:3}: {}", g.group, g.raw_hex);
            if let Some(t) = g.text() {
                println!("           text: \"{t}\"");
            }
            for (i, c) in g.cells.iter().enumerate() {
                let val = c
                    .value
                    .map(|x| format!("{x:.3} {}", c.unit))
                    .or_else(|| c.text.as_ref().map(|t| format!("\"{t}\"")))
                    .unwrap_or_else(|| "raw".into());
                let what = match matched.and_then(|d| d.label(g.group, i as u8)) {
                    Some(l) if l.unit.is_empty() => l.name.clone(),
                    Some(l) => format!("{} ({})", l.name, l.unit),
                    None => "unlabeled".into(),
                };
                println!(
                    "    cell {i}  f=0x{:02X} a={:3} b={:3}  {val:<18} {what}",
                    c.formula, c.a, c.b
                );
            }
        }
    }

    if !rep.responded() {
        bail!("the engine did not answer any identification request over VW TP2.0 (0x01)");
    }
    Ok(())
}

pub fn run(reg: &Registry, action: ObdAction) -> Result<()> {
    match action {
        ObdAction::Pids { json } => {
            if json {
                let rows: Vec<_> = obd::channels()
                    .iter()
                    .map(|c| {
                        serde_json::json!({
                            "pid": c.pid, "key": c.key, "name": c.name, "unit": c.unit,
                            "min": c.min, "max": c.max, "warn": c.warn, "crit": c.crit,
                            "group": c.group.as_str(), "derived": c.is_derived(),
                        })
                    })
                    .collect();
                println!("{}", serde_json::to_string_pretty(&rows)?);
            } else {
                for c in obd::channels() {
                    let tag = if c.is_derived() { "*" } else { " " };
                    println!(
                        "{:02X}{tag} {:<24} {:<10} {:<9} {}",
                        c.pid,
                        c.key,
                        c.group.as_str(),
                        c.unit,
                        c.name
                    );
                }
                println!("(* = derived)");
            }
        }
        ObdAction::Supported(conn) => with_diag(reg, &conn, |d| {
            let set = ObdSession::new().discover(d).map_err(|e| anyhow!("{e}"))?;
            println!(
                "VIN       : {}",
                obd::read_vin(d).unwrap_or_else(|| "?".into())
            );
            let list: Vec<String> = set.iter().map(|p| format!("{p:02X}")).collect();
            println!("Supported : {}", list.join(" "));
            let known: Vec<&str> = set
                .iter()
                .flat_map(|&p| obd::channels_for_pid(p).map(|c| c.key))
                .collect();
            println!("Channels  : {}", known.join(", "));
            Ok(())
        })?,
        ObdAction::Read {
            conn,
            run,
            json,
            out,
            trigger,
            pids,
        } => {
            let pids: Vec<u8> = pids.iter().map(|s| parse_pid(s)).collect::<Result<_>>()?;
            run_read(reg, &conn, &run, json, out.as_deref(), &trigger, pids)?
        }
        ObdAction::Readiness(args) => run_inspect(reg, &args, only(|s| s.readiness = true), 0)?,
        ObdAction::Freeze { args, frame } => {
            run_inspect(reg, &args, only(|s| s.freeze = true), frame)?
        }
        ObdAction::Info(args) => run_inspect(reg, &args, only(|s| s.info = true), 0)?,
        ObdAction::Dtcs(args) => run_inspect(reg, &args, only(|s| s.dtcs = true), 0)?,
        ObdAction::Engine(a) => engine(reg, &a)?,
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine_args(groups: &str) -> EngineArgs {
        EngineArgs {
            driver: None,
            sim: true,
            port: None,
            baud: None,
            bus: None,
            opts: Vec::new(),
            session: "0x89".into(),
            timeout_ms: 500,
            id_timeout_ms: 1000,
            groups: Some(groups.into()),
            enginedefs: std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../enginedefs"),
            no_dtcs: false,
            json: true,
        }
    }

    #[test]
    fn engine_sim_identifies_and_reads_groups() {
        // The simulated engine at TP2.0 address 0x01 answers identify + a
        // measuring group over KWP2000 (no hardware, no module-map file).
        let reg = Registry::new();
        engine(&reg, &engine_args("1,2")).unwrap();
    }

    #[test]
    fn engine_session_and_groups_parse() {
        assert_eq!(parse_engine_session("0x89").unwrap(), Some(0x89));
        assert_eq!(parse_engine_session("none").unwrap(), None);
        assert_eq!(parse_engine_groups(None).unwrap(), vec![1, 2, 3]);
        assert_eq!(parse_engine_groups(Some("1, 2 ,3")).unwrap(), vec![1, 2, 3]);
        assert!(parse_engine_groups(Some("x")).is_err());
    }

    fn args(all: bool) -> InspectArgs {
        InspectArgs {
            conn: ObdConn {
                driver: "obdsim".into(),
                port: None,
                baud: None,
                bus: None,
                timeout_ms: 100,
                tx_id: None,
                opts: Vec::new(),
            },
            all_ecus: all,
            json: true,
            cvn_ref: None,
        }
    }

    #[test]
    fn obdsim_engine_only_and_all_ecus() {
        let reg = Registry::new();
        let e = inspect_ecus(&reg, &args(false), Sections::ALL, 0).unwrap();
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].0, 0x7E0);
        assert!(e[0].2.readiness.as_ref().unwrap().status.mil);
        let all = inspect_ecus(&reg, &args(true), Sections::ALL, 0).unwrap();
        assert_eq!(
            all.iter().map(|(t, _, _)| *t).collect::<Vec<_>>(),
            [0x7E0, 0x7E1]
        );
        let j = ecus_json(&all).unwrap();
        assert_eq!(j["ecus"][0]["rx"], "7E8");
        assert_eq!(j["ecus"][1]["label"], "transmission");
        assert_eq!(j["ecus"][0]["info"]["cvns"][0], "1A2B3C4D");
        assert_eq!(j["ecus"][0]["dtcs"]["pending"][0]["code"], "P0299");
        // Text output must not panic for any section mix.
        for (_, _, i) in &all {
            print_inspection(i);
        }
    }

    /// `obd read --out` over core IsoTp on the fault bus (OBD ECU on 7E0, a
    /// second responder and foreign traffic on the bus): the adapter drops
    /// mid-recording, comes back on the third re-open, and the CSV stays a
    /// well-formed Live log with no invented values.
    #[test]
    fn obd_recording_survives_a_dropped_adapter() {
        use opentune_core::protocol::faultlink::{
            raw_responder, FailKind, Fault, FaultBus, FaultLink, SimNode,
        };
        use opentune_core::protocol::IsoTp;
        use opentune_core::resilient::{
            run_resilient, Clock, ReconnectPolicy, RunLimits, RunOptions, VirtualClock,
        };
        use opentune_core::OwnedDiag;

        let clock = VirtualClock::new(1_700_000_000_000);
        let bus = FaultBus::new()
            .with_node(SimNode::obd(0x7E0, 0x7E8, raw_responder(SimEcu::demo(0))))
            .with_node(SimNode::obd(0x7E1, 0x7E9, raw_responder(SimEcu::demo(5))))
            .with_noise(0x280, &[0; 8])
            .with_clock(clock.clone());
        // Functional requests (7DF, both ECUs answer), the engine's reply
        // taken on 7E8, flow control sent physically to 7E0.
        let diag = |l: FaultLink| -> Box<dyn RawDiag> {
            let mut tp = IsoTp::new(Box::new(l), 0x7DF, 0x7E8);
            tp.fc_tx_id = Some(0x7E0);
            Box::new(OwnedDiag::new(Box::new(tp), 50))
        };
        /// Unplugs the adapter after `after` requests.
        struct Trigger {
            inner: Box<dyn RawDiag>,
            bus: FaultBus,
            after: u32,
        }
        impl RawDiag for Trigger {
            fn request(&mut self, req: &[u8]) -> std::result::Result<Vec<u8>, String> {
                if self.after == 0 {
                    self.bus.fail(Fault::UntilReopen(FailKind::Io));
                }
                self.after = self.after.saturating_sub(1);
                self.inner.request(req)
            }
        }
        let mut first = diag(bus.link());
        let mut session = ObdSession::new();
        session.discover(first.as_mut()).unwrap();
        // Two good polls (one 3-PID request each), then unplugged.
        let link: Box<dyn RawDiag> = Box::new(Trigger {
            inner: first,
            bus: bus.clone(),
            after: 2,
        });
        bus.refuse_opens(2);
        let mut job = ObdJob {
            session,
            pids: vec![0x0C, 0x05, 0x0D],
            discovered: true,
            out: ReadOut::Csv(Vec::new()),
        };
        let b2 = bus.clone();
        let mut reopen = move || -> std::result::Result<Box<dyn RawDiag>, String> {
            b2.reopen().map(diag).map_err(|e| e.to_string())
        };
        let opts = RunOptions {
            limits: RunLimits {
                rounds: Some(6),
                duration_ms: None,
                interval_ms: 1000,
            },
            policy: ReconnectPolicy {
                dead_after: 2,
                initial_backoff_ms: 500,
                ..ReconnectPolicy::reconnecting()
            },
            stop: None,
            clock: &clock,
        };
        let rep = run_resilient(&mut job, link, &mut reopen, &opts).unwrap();
        assert_eq!((rep.drops, rep.reconnects, rep.reopen_attempts), (1, 1, 3));
        assert_eq!(rep.dead_rounds, 2);
        // Never a hot spin: intervals, a dead-round backoff and 3 attempts.
        assert!(clock.sleeps().iter().all(|&s| s > 0));
        assert!(clock.now_ms() >= 3 * 1000 + 500 + 500 + 1000 + 2000);
        // The re-opened session re-learned the ECU from scratch.
        assert_eq!(job.session.multi_pid(), Some(true));
        assert!(job.session.absent().is_empty());

        let ReadOut::Csv(buf) = job.out else {
            unreachable!()
        };
        let mut csv = format!("{}\n", obd::LIVE_LOG_HEADER);
        csv.push_str(&String::from_utf8(buf).unwrap());
        let rows: Vec<Vec<&str>> = csv
            .lines()
            .skip(1)
            .map(|l| l.split(',').collect())
            .collect();
        assert!(rows.iter().all(|r| r.len() == 8), "{csv}");
        let states: Vec<&str> = rows
            .iter()
            .filter(|r| r[1] == "link")
            .map(|r| r[7])
            .collect();
        assert_eq!(
            states,
            ["lost", "reopen-failed", "reopen-failed", "reconnected"]
        );
        let rpm: Vec<&str> = rows
            .iter()
            .filter(|r| r[1] == "rpm")
            .map(|r| r[4])
            .collect();
        assert_eq!(rpm, ["1800", "1800", "", "", "1800", "1800"]);
        let log = opentune_telemetry::logview::parse(
            &csv,
            &opentune_telemetry::logview::ParseOptions::default(),
        )
        .unwrap();
        assert_eq!(
            log.format,
            opentune_telemetry::logview::LogFormat::OpentuneLong
        );
        let names: Vec<&str> = log.channels.iter().map(|c| c.name.as_str()).collect();
        assert!(names.contains(&"Engine speed") && names.contains(&"Vehicle speed"));
        assert!(log
            .notes
            .iter()
            .any(|n| n.contains("Link status = reconnected")));
    }

    #[test]
    fn value_formatting() {
        assert_eq!(num(1726.0), "1726");
        assert_eq!(num(50.196), "50.2");
        assert_eq!(num(-0.001), "0");
        assert_eq!(
            fmt_value(&ObdValue::Array(vec![Some(450.0), None])),
            "450 / -"
        );
    }
}
