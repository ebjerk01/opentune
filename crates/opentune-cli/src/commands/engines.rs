//! The data-driven diagnostic engines over a driver's `DiagTransport`:
//! coding, adaptation, auto-scan, service functions, logging, and the
//! offline UDS simulator.
use crate::cli::{AdaptAction, CodingAction, CodingConn, ServiceAction};
use crate::context::CliContext;
use anyhow::{anyhow, Context, Result};
use opentune_core::{ConnectConfig, Interface, Registry};

/// Open the `conn`'s driver and borrow its diagnostic transport, erroring
/// clearly when the driver cannot expose one.
/// Apply serial-port overrides from the environment to a connect config, so a
/// live serial driver (e.g. `elm327obd`) can be pointed at whatever device it
/// enumerates as without a per-command flag:
///   `OPENTUNE_PORT=/dev/ttyUSB1 OPENTUNE_BAUD=115200 opentune autoscan …`
/// Unset variables leave the driver's own defaults (elm327obd: /dev/ttyUSB0
/// @38400) untouched.
fn apply_serial_env(cfg: &mut ConnectConfig) {
    if let Ok(port) = std::env::var("OPENTUNE_PORT") {
        if !port.trim().is_empty() {
            cfg.options.insert("port".into(), port);
        }
    }
    if let Ok(baud) = std::env::var("OPENTUNE_BAUD") {
        if !baud.trim().is_empty() {
            cfg.options.insert("baud".into(), baud);
        }
    }
}

fn open_coding_driver(reg: &Registry, conn: &CodingConn) -> Result<Box<dyn Interface>> {
    let mut drv = reg
        .make(&conn.driver)
        .ok_or_else(|| anyhow!("unknown driver '{}'", conn.driver))?;
    let mut cfg = ConnectConfig::default();
    if let Some(store) = &conn.store {
        cfg.options
            .insert("coding_store".into(), store.to_string_lossy().into_owned());
    }
    apply_serial_env(&mut cfg);
    drv.open(&cfg)
        .map_err(|e| anyhow!("open {}: {e}", conn.driver))?;
    Ok(drv)
}

/// Load and semantically validate a coding definition from `conn.def`.
fn load_coding_def(conn: &CodingConn) -> Result<opentune_diag::coding::CodingDef> {
    let text = std::fs::read_to_string(&conn.def)
        .with_context(|| format!("read coding def {}", conn.def.display()))?;
    let def = opentune_diag::coding::CodingDef::from_json(&text)
        .map_err(|e| anyhow!("parse coding def {}: {e}", conn.def.display()))?;
    def.validate()
        .map_err(|e| anyhow!("invalid coding def {}: {e}", conn.def.display()))?;
    Ok(def)
}

/// Open a driver that exposes a diagnostic transport, optionally backing the
/// `mock` driver's offline UDS with a `--store` JSON. Shared by the adaptation,
/// auto-scan and service-function subcommands.
fn open_diag_driver(
    reg: &Registry,
    driver: &str,
    store: Option<&std::path::Path>,
) -> Result<Box<dyn Interface>> {
    let mut drv = reg
        .make(driver)
        .ok_or_else(|| anyhow!("unknown driver '{driver}'"))?;
    let mut cfg = ConnectConfig::default();
    if let Some(store) = store {
        cfg.options
            .insert("coding_store".into(), store.to_string_lossy().into_owned());
    }
    apply_serial_env(&mut cfg);
    drv.open(&cfg).map_err(|e| anyhow!("open {driver}: {e}"))?;
    Ok(drv)
}

/// Parse a whitespace-tolerant hex-byte string (`"22 F1 90"` or `"22F190"`).
fn parse_hex_vec(s: &str) -> Result<Vec<u8>> {
    let clean: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    if !clean.len().is_multiple_of(2) {
        return Err(anyhow!("hex string '{s}' has an odd number of digits"));
    }
    (0..clean.len())
        .step_by(2)
        .map(|i| {
            u8::from_str_radix(&clean[i..i + 2], 16)
                .map_err(|_| anyhow!("invalid hex byte in '{s}'"))
        })
        .collect()
}

/// Dispatch the `simulate` subcommand: run the in-memory UDS server offline.
pub fn run_simulate(
    dids: &[String],
    require_security_write: bool,
    requests: &[String],
) -> Result<()> {
    use opentune_udssim::server::{ServerConfig, UdsServer};

    let config = ServerConfig {
        require_security_for_write: require_security_write,
        ..Default::default()
    };
    let mut server = UdsServer::with_config(config);

    for d in dids {
        let (id, hex) = d
            .split_once('=')
            .ok_or_else(|| anyhow!("--did expects ID=HEX, got '{d}'"))?;
        let did = u16::from_str_radix(id.trim().trim_start_matches("0x"), 16)
            .map_err(|_| anyhow!("invalid DID '{id}' (expected hex, e.g. F190)"))?;
        server.set_did(did, parse_hex_vec(hex)?);
    }

    for r in requests {
        let req = parse_hex_vec(r)?;
        let resp = server.handle(&req);
        println!("-> {:<20} <- {}", hex_bytes(&req), hex_bytes(&resp));
    }
    Ok(())
}

/// Format bytes as uppercase, space-separated hex.
fn hex_bytes(b: &[u8]) -> String {
    b.iter()
        .map(|x| format!("{x:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Build the `log` command's fast-logging policy from its flags, validating
/// that every dynamic DID it may use lies in 0xF200..=0xF3FF.
pub fn fast_log_config(
    fast: bool,
    dynamic_did: &str,
    max_record: usize,
    session: Option<&str>,
) -> Result<opentune_definitions::logdef::FastLogConfig> {
    let did = crate::util::parse_num(dynamic_did)?;
    let first_did = u16::try_from(did)
        .map_err(|_| anyhow!("--dynamic-did {dynamic_did} is not a 16-bit DID"))?;
    let session = session
        .map(|s| {
            crate::util::parse_num(s).and_then(|v| {
                u8::try_from(v).map_err(|_| anyhow!("--fast-session {s} is not one byte"))
            })
        })
        .transpose()?;
    let cfg = opentune_definitions::logdef::FastLogConfig {
        enabled: fast,
        first_did,
        max_record_len: max_record,
        session,
        ..Default::default()
    };
    cfg.validate().map_err(|e| anyhow!("--dynamic-did: {e}"))?;
    Ok(cfg)
}

/// `log --gps`: the GPS source and how to pair it with the log.
pub struct LogGps {
    /// Serial port or recorded NMEA file.
    pub source: String,
    /// Baud rate for a UART receiver.
    pub baud: u32,
    /// Explicit vehicle-speed channel id for `speed_error_kmh`.
    pub speed_param: Option<String>,
}

/// Dispatch the `log` subcommand: parse a logger.xml and log live data to CSV,
/// per-channel polling or (with `fast.enabled`) over UDS 0x2C dynamic DIDs.
/// The achieved rate and the mode (with the fallback reason) go to stderr.
/// With `gps`, each round also gets the GPS channels. The log runs on the
/// resilient loop: `--rounds 0` until Ctrl-C / `--duration`, and with
/// `--reconnect` a lost adapter is closed, re-opened with the same settings
/// (backing off) and the session restarted.
#[allow(clippy::too_many_arguments)]
pub fn run_log(
    reg: &Registry,
    def_path: &std::path::Path,
    driver: &str,
    store: Option<&std::path::Path>,
    timeout_ms: u64,
    run: &crate::livelog::RunArgs,
    out: Option<&std::path::Path>,
    params: &[String],
    fast: opentune_definitions::logdef::FastLogConfig,
    gps: Option<LogGps>,
    ssm: &crate::ssm_log::SsmLogArgs,
    trigger: &crate::livelog::TriggerArgs,
) -> Result<()> {
    use opentune_core::resilient::{RunOptions, SystemClock};
    use opentune_core::{InterfaceDiag, RawDiag};
    use opentune_definitions::logdef::{LiveSession, LogMode};

    let triggers = trigger.load()?;
    let split = trigger.split || triggers.as_ref().is_some_and(|t| t.splits());
    if split && out.is_none() {
        return Err(anyhow!(
            "--split (or a split trigger) needs --out: the windows go to <out>-001.csv, …"
        ));
    }

    let raw = std::fs::read(def_path)
        .with_context(|| format!("read logger def {}", def_path.display()))?;
    let src = String::from_utf8_lossy(&raw);
    let def = opentune_definitions::logdef::load(&src)
        .map_err(|e| anyhow!("parse logger def {}: {e}", def_path.display()))?;

    let ids: Vec<&str> = params.iter().map(String::as_str).collect();
    let limits = run.limits()?;
    let policy = run.policy()?;

    // The same driver + config every (re)open: an owning transport that
    // closes the driver when a lost link is dropped. `--transport ssm|ssm-can`
    // opens the SSM transport instead.
    let open_link = || -> Result<Box<dyn RawDiag>> {
        if let Some(d) = crate::ssm_log::open(reg, driver, store, timeout_ms, ssm)? {
            return Ok(d);
        }
        let drv = open_diag_driver(reg, driver, store)?;
        let d = InterfaceDiag::new(drv, timeout_ms)
            .map_err(|_| anyhow!("driver '{driver}' does not expose a diagnostic transport"))?;
        Ok(Box::new(d))
    };
    let mut link = open_link()?;
    let (def, fast) = crate::ssm_log::prepare(link.as_mut(), def, fast, ssm, &ids)?;

    let mut session = LiveSession::new(&def, &ids, fast).map_err(|e| anyhow!("{e}"))?;
    let mut gps = match gps {
        Some(g) => {
            let mut feed = if run.reconnect {
                opentune_telemetry::gps::open_source_reopening(
                    &g.source,
                    g.baud,
                    policy.initial_backoff_ms,
                    policy.max_backoff_ms,
                )
            } else {
                opentune_telemetry::gps::open_source(&g.source, g.baud)
            }
            .map_err(|e| anyhow!("{e}"))?;
            feed.wait_ready(std::time::Duration::from_millis(2500));
            let logger = opentune_definitions::logdef::GpsLogger::new(
                feed,
                session.params(),
                g.speed_param.as_deref(),
            )
            .map_err(|e| anyhow!("--gps-speed-param: {e}"))?;
            let speed = match logger.speed_channel() {
                Some(i) => format!(
                    "speed_error_kmh vs '{}'",
                    session.params().get(i).map_or("?", |p| p.id.as_str())
                ),
                None => "no vehicle-speed channel, no speed_error_kmh".into(),
            };
            eprintln!("gps: {} ({speed})", logger.describe());
            Some(logger)
        }
        None => None,
    };
    if let Some(set) = &triggers {
        let mut ids: Vec<&str> = session.params().iter().map(|p| p.id.as_str()).collect();
        if let Some(g) = &gps {
            ids.extend(g.channel_ids());
        }
        crate::livelog::warn_missing_channels(set, &ids);
    }
    let started = session.start(link.as_mut()).clone();
    match started.mode {
        LogMode::Fast2c => {
            let dids: Vec<String> = started
                .dynamic_dids
                .iter()
                .map(|d| {
                    format!(
                        "0x{:04X} ({} B, {} ch)",
                        d.did,
                        d.record_len,
                        d.channels.len()
                    )
                })
                .collect();
            eprintln!(
                "mode: fast-2c via {}; {} channel(s) polled individually",
                dids.join(", "),
                started.polled.len()
            );
            for n in &started.notes {
                eprintln!("  note: {n}");
            }
        }
        LogMode::Polling => eprintln!(
            "mode: polling ({})",
            started.reason.as_deref().unwrap_or("no reason given")
        ),
        LogMode::Ssm => {
            eprintln!("mode: ssm-a8");
            for n in &started.notes {
                eprintln!("  note: {n}");
            }
        }
    }
    if run.open_ended() {
        eprintln!("logging until Ctrl-C");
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
        eprintln!("link: re-opening driver '{driver}'");
        open_link().map_err(|e| format!("{e:#}"))
    };
    // The file / stdout, behind the trigger layer with --trigger.
    let mut sink = crate::livelog::CsvOut::open(out, triggers, split)?;
    let report = session.run_csv_resilient(link, &mut reopen, &opts, gps.as_mut(), &mut sink)?;
    let triggered = sink.finish()?;
    let st = session.status().clone();

    if st.mode == LogMode::Polling && started.mode == LogMode::Fast2c {
        eprintln!(
            "mode: fell back to polling mid-log ({})",
            st.reason.as_deref().unwrap_or("no reason given")
        );
    }
    let channels = session.params().len();
    let rounds = report.rounds;
    let elapsed = report.elapsed_ms as f64 / 1000.0;
    let rate = if elapsed > 0.0 {
        rounds as f64 / elapsed
    } else {
        0.0
    };
    eprintln!(
        "{rounds} sample(s) of {channels} channel(s) in {elapsed:.3} s: {rate:.1} samples/s \
         ({:.1} channel values/s), {:.2} requests/sample, {} setup request(s), {} re-define(s)",
        rate * channels as f64,
        st.requests_per_tick(),
        st.setup_requests,
        st.redefines
    );
    if let Some(line) = crate::livelog::link_summary(&report) {
        eprintln!("{line}");
    }
    if let Some(g) = &gps {
        let (good, ticks) = g.good_ticks();
        eprintln!(
            "gps: {good} of {ticks} sample(s) with a good fix; {}",
            g.stats()
        );
    }
    if let Some(o) = &triggered {
        for line in crate::livelog::trigger_summary(o) {
            eprintln!("{line}");
        }
    }
    if let Some(path) = out {
        match &triggered {
            Some(o) if split => println!(
                "Logged {rounds} round(s); {} window file(s) next to {}",
                o.files.len(),
                path.display()
            ),
            _ => println!("Logged {rounds} round(s) to {}", path.display()),
        }
    }
    Ok(())
}

/// Dispatch the `adaptation` subcommand.
pub fn run_adaptation(
    ctx: &CliContext,
    def_path: &std::path::Path,
    driver: &str,
    store: Option<&std::path::Path>,
    timeout_ms: u64,
    action: AdaptAction,
) -> Result<()> {
    use opentune_core::CoreDiag;
    use opentune_diag::adaptation::AdaptationDef;

    let text = std::fs::read_to_string(def_path)
        .with_context(|| format!("read adaptation def {}", def_path.display()))?;
    let def = AdaptationDef::from_json(&text)
        .map_err(|e| anyhow!("parse adaptation def {}: {e}", def_path.display()))?;
    def.validate()
        .map_err(|e| anyhow!("invalid adaptation def {}: {e}", def_path.display()))?;

    match action {
        AdaptAction::List => {
            println!("Adaptation channels in {} ({}):", def.name, def.id);
            for ch in &def.channels {
                println!("  {:<24} {}", ch.name, ch.kind.tag());
            }
        }
        AdaptAction::Read { channel } => {
            let mut drv = open_diag_driver(ctx.registry(), driver, store)?;
            let transport = drv.diag().ok_or_else(|| {
                anyhow!("driver '{driver}' does not expose a diagnostic transport")
            })?;
            let mut diag = CoreDiag::new(transport, timeout_ms);
            let r = opentune_diag::adaptation::read_value(&mut diag, &def, &channel)
                .map_err(|e| anyhow!("{e}"))?;
            println!(
                "{}: raw={} engineering={} {}",
                r.channel, r.raw, r.engineering, r.unit
            );
        }
        AdaptAction::Actuator { action } => {
            super::actuator::run(ctx, &def, &text, driver, store, timeout_ms, action)?
        }
        kwp => super::kwp_adapt::run(ctx, &def, driver, timeout_ms, kwp)?,
    }
    Ok(())
}

/// One DTC line of `autoscan --verbose`: code with failure type, the raw three
/// bytes, status and description.
fn dtc_line(d: &opentune_diag::autoscan::Dtc) -> String {
    let mut s = d.full_code();
    if let Some(raw) = d.raw_hex() {
        s.push_str(&format!(" (0x{raw})"));
    }
    if let Some(st) = d.status {
        s.push_str(&format!(" [{st:02X}]"));
    }
    if let Some(state) = d.state() {
        s.push_str(&format!(" {}:", state.label()));
    }
    format!("{s} {}", d.description)
}

/// Dispatch the `autoscan` subcommand (read-only whole-vehicle scan).
#[allow(clippy::too_many_arguments)]
pub fn run_autoscan(
    reg: &Registry,
    modules_path: &std::path::Path,
    driver: &str,
    link: &crate::cli::LinkArgs,
    store: Option<&std::path::Path>,
    timeout_ms: u64,
    json: bool,
    verbose: bool,
) -> Result<()> {
    use opentune_core::CoreDiag;
    use opentune_diag::autoscan::VehicleModules;

    let text = std::fs::read_to_string(modules_path)
        .with_context(|| format!("read module map {}", modules_path.display()))?;
    let modules = VehicleModules::from_json(&text)
        .map_err(|e| anyhow!("parse module map {}: {e}", modules_path.display()))?;
    // A bad flag is refused once, before anything opens.
    link.apply(&mut ConnectConfig::default())?;

    // Bind the adapter to each module's own addressing before probing it (as
    // the desktop does): one binding would send every module's requests to the
    // one ECU it is bound to. A UDS/OBD module binds the adapter to its
    // request/response CAN ids; a KWP (VW TP2.0) module instead opens a TP2.0
    // channel to its logical address (the driver builds it on `open`), over
    // which the scan speaks KWP2000 — the same config shape opentune-dsg uses.
    // A module that cannot be reached (its TP2.0 channel never sets up, the
    // adapter errors on open) must be recorded absent/unreachable and the scan
    // must continue to the next module — a non-answering module (an absent
    // cluster, a gearbox on a manual car) must never hard-abort the whole scan.
    // `scan_each` contains a per-module open failure at that boundary: the
    // closure opens the module's transport, propagating any failure with `?`,
    // and that module is reported unreachable with the reason.
    let scan = opentune_diag::autoscan::scan_each(
        &modules,
        |m| -> std::result::Result<opentune_diag::autoscan::ModuleResult, String> {
            let mut drv = reg
                .make(driver)
                .ok_or_else(|| format!("unknown driver '{driver}'"))?;
            let mut cfg = match m.protocol {
                opentune_diag::autoscan::Protocol::Kwp => {
                    let addr = m.tp20_addr.ok_or_else(|| {
                        format!(
                            "module '{}' is protocol kwp but declares no tp20_addr",
                            m.name
                        )
                    })?;
                    let mut c = ConnectConfig {
                        protocol: opentune_core::Protocol::Vwtp20,
                        diag_layer: opentune_core::DiagLayer::Kwp2000,
                        tx_id: u32::from(addr),
                        rx_id: 0x300,
                        ..ConnectConfig::default()
                    };
                    c.options.insert("transport".into(), "tp20".into());
                    c.options
                        .insert("tp20_addr".into(), format!("0x{addr:02X}"));
                    c
                }
                _ => ConnectConfig {
                    tx_id: m.req_id,
                    rx_id: m.resp_id,
                    ..ConnectConfig::default()
                },
            };
            if let Some(store) = store {
                cfg.options
                    .insert("coding_store".into(), store.to_string_lossy().into_owned());
            }
            apply_serial_env(&mut cfg);
            link.apply(&mut cfg).map_err(|e| e.to_string())?;
            drv.open(&cfg).map_err(|e| format!("open {driver}: {e}"))?;
            let transport = drv.diag().ok_or_else(|| {
                format!("driver '{driver}' does not expose a diagnostic transport")
            })?;
            let result = {
                let mut diag = CoreDiag::new(transport, timeout_ms);
                opentune_diag::autoscan::scan_module(&mut diag, m)
            };
            let _ = drv.close();
            Ok(result)
        },
    );

    // `--json`: the whole VehicleScan (codes, status, descriptions, identity
    // DIDs) as pretty JSON on stdout, nothing else, so it can be piped.
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&scan).context("serialise scan result")?
        );
        return Ok(());
    }

    let present = scan.present().count();
    println!(
        "Scanned {} modules: {} present, {} DTC(s) total",
        scan.modules.len(),
        present,
        scan.dtc_count()
    );
    if scan.no_fault_count() > 0 {
        println!(
            "Plus {} code(s) listed without a fault (not tested yet, or passed){}",
            scan.no_fault_count(),
            if verbose { "" } else { "; see --verbose" }
        );
    }
    for m in &scan.modules {
        let mark = if m.present { "+" } else { "-" };
        print!("  [{mark}] {:<24}", m.name);
        if let Some(id) = &m.identity {
            if let Some(vin) = &id.vin {
                print!(" VIN={vin}");
            }
        }
        if !m.dtcs.is_empty() {
            print!(" {} DTC(s)", m.dtcs.len());
        }
        if !m.no_fault.is_empty() {
            print!(" {} without a fault", m.no_fault.len());
        }
        if let Some(err) = &m.error {
            print!(" ({err})");
        }
        println!();
        if verbose {
            // Each DTC (code, status byte, description) and identity DID under
            // the module, decoded by the shared opentune-dtc database.
            if let Some(id) = &m.identity {
                for d in &id.dids {
                    let val = d.text.clone().unwrap_or_else(|| {
                        d.raw.iter().map(|b| format!("{b:02X}")).collect::<String>()
                    });
                    println!("        DID 0x{:04X} {:<18} {}", d.did, d.label, val);
                }
            }
            for d in &m.dtcs {
                println!("        {}", dtc_line(d));
            }
            if !m.no_fault.is_empty() {
                println!("        Not faults (not tested yet, or passed):");
                for d in &m.no_fault {
                    println!("          {}", dtc_line(d));
                }
            }
        }
    }
    Ok(())
}

/// A [`SeedKey`](opentune_core::protocol::seedkey::SeedKey) handler used as a
/// service script's [`KeyProvider`](opentune_diag::servicefn::KeyProvider).
struct SeedKeyProvider(Box<dyn opentune_core::protocol::seedkey::SeedKey>);

impl opentune_diag::servicefn::KeyProvider for SeedKeyProvider {
    fn key(&self, seed: &[u8], level: u8) -> std::result::Result<Vec<u8>, String> {
        self.0.compute(seed, level).map_err(|e| e.to_string())
    }
}

/// Dispatch the `service` subcommand.
pub fn run_service(
    ctx: &CliContext,
    script_path: &std::path::Path,
    driver: &str,
    store: Option<&std::path::Path>,
    timeout_ms: u64,
    seedkey: Option<&str>,
    action: ServiceAction,
) -> Result<()> {
    use opentune_core::CoreDiag;
    use opentune_diag::servicefn::{run_script, RunOptions, ServiceScript};

    let text = std::fs::read_to_string(script_path)
        .with_context(|| format!("read service script {}", script_path.display()))?;
    let script = ServiceScript::from_json(&text)
        .map_err(|e| anyhow!("parse service script {}: {e}", script_path.display()))?;

    let dry_run = matches!(action, ServiceAction::Plan);
    if let ServiceAction::Run { ack } = &action {
        if !ack {
            return Err(anyhow!(
                "`service run` sends real requests; re-run with --ack (or use `service plan`)"
            ));
        }
    }

    let key = seedkey
        .map(|id| ctx.require_seed_key(id).map(SeedKeyProvider))
        .transpose()?;

    let mut drv = open_diag_driver(ctx.registry(), driver, store)?;
    let transport = drv
        .diag()
        .ok_or_else(|| anyhow!("driver '{driver}' does not expose a diagnostic transport"))?;
    let mut diag = CoreDiag::new(transport, timeout_ms);

    let opts = RunOptions {
        dry_run,
        skip_waits: false,
    };
    // OpenTune ships no OEM seed/key provider: without `--seedkey` (resolved by
    // an embedding build) a secured script errors cleanly.
    let key = key
        .as_ref()
        .map(|k| k as &dyn opentune_diag::servicefn::KeyProvider);
    let report = run_script(&mut diag, &script, key, &opts).map_err(|e| anyhow!("{e}"))?;

    println!(
        "Service '{}': {:?}{}",
        report.script_id,
        report.outcome,
        if report.security_unlocked {
            " (security unlocked)"
        } else {
            ""
        }
    );
    for s in &report.steps {
        println!(
            "  #{:<2} {:<20} {:?}  {}",
            s.index, s.op, s.status, s.detail
        );
    }
    Ok(())
}

/// Resolve a user-supplied value for `name`: a number (decimal or `0x` hex), or
/// an enum option label declared for that parameter.
fn resolve_coding_value(
    def: &opentune_diag::coding::CodingDef,
    name: &str,
    value: &str,
) -> Result<u64> {
    let v = value.trim();
    let num = if let Some(hex) = v.strip_prefix("0x").or_else(|| v.strip_prefix("0X")) {
        u64::from_str_radix(hex, 16).ok()
    } else {
        v.parse::<u64>().ok()
    };
    if let Some(n) = num {
        return Ok(n);
    }
    // Not numeric: try to match an enum option label.
    let param = def
        .param(name)
        .ok_or_else(|| anyhow!("unknown parameter '{name}'"))?;
    param
        .options
        .iter()
        .find(|o| o.label.eq_ignore_ascii_case(v))
        .map(|o| o.value)
        .ok_or_else(|| {
            anyhow!("value '{value}' is neither a number nor a known option of '{name}'")
        })
}

/// Print one coding's blocks as `DID  hex`.
fn print_coding_blocks(coding: &opentune_diag::coding::Coding) {
    for b in &coding.blocks {
        let hex: String = b.bytes.iter().map(|x| format!("{x:02X}")).collect();
        println!("  0x{:04X}  {}", b.did, hex);
    }
}

/// Print a write report's plan (byte + parameter changes) and its outcome.
fn print_coding_report(rep: &opentune_diag::coding::WriteReport) {
    if rep.security_required {
        println!("note: this module requires SecurityAccess (0x27) to be unlocked first");
    }
    if rep.param_changes.is_empty() {
        println!("No parameter changes.");
    } else {
        println!("Parameter changes:");
        for pc in &rep.param_changes {
            println!(
                "  {:<20} {} ({}) -> {} ({})",
                pc.name, pc.old.0, pc.old.1, pc.new.0, pc.new.1
            );
        }
    }
    if !rep.byte_changes.is_empty() {
        println!("Byte changes:");
        for bc in &rep.byte_changes {
            println!(
                "  0x{:04X}[{}] 0x{:02X} -> 0x{:02X}",
                bc.did, bc.byte, bc.old, bc.new
            );
        }
    }
    match &rep.outcome {
        opentune_diag::coding::WriteOutcome::Planned => {
            println!("Outcome: planned (dry run, nothing written)")
        }
        opentune_diag::coding::WriteOutcome::NoChange => {
            println!("Outcome: no change (nothing written)")
        }
        opentune_diag::coding::WriteOutcome::Verified => println!("Outcome: written and verified"),
        opentune_diag::coding::WriteOutcome::Unverified => {
            println!("Outcome: written (verify skipped)")
        }
        opentune_diag::coding::WriteOutcome::PendingRestart => println!(
            "Outcome: written and acknowledged, NOT verified: the module applies it after a \
             restart; restart it and read the coding again"
        ),
        opentune_diag::coding::WriteOutcome::VerifyFailed { did } => {
            println!("Outcome: VERIFY FAILED for block 0x{did:04X}")
        }
        opentune_diag::coding::WriteOutcome::WriteError {
            uncertain_did,
            message,
        } => println!(
            "Outcome: WRITE ERROR at block 0x{uncertain_did:04X} ({message}); backup retained"
        ),
    }
}

/// Create `path` with `text`, refusing to overwrite an existing file.
fn write_new(path: &std::path::Path, text: &str) -> Result<()> {
    use std::io::Write;
    std::fs::File::create_new(path)
        .with_context(|| format!("create {} (it must not exist yet)", path.display()))?
        .write_all(text.as_bytes())
        .with_context(|| format!("write {}", path.display()))
}

/// `coding asbuilt`: check every line checksum of an As-Built file and
/// optionally export one module's blocks as a `mock` coding store.
fn run_asbuilt_check(
    input: &std::path::Path,
    module: Option<&str>,
    store_out: Option<&std::path::Path>,
) -> Result<()> {
    use opentune_diag::coding::asbuilt;
    let text =
        std::fs::read_to_string(input).with_context(|| format!("read {}", input.display()))?;
    let (lines, skipped) = if text.trim_start().starts_with('<') {
        let ab = asbuilt::parse_ab_xml(&text).map_err(|e| anyhow!("{e}"))?;
        (ab.lines, ab.skipped)
    } else {
        (
            asbuilt::parse_text(&text).map_err(|e| anyhow!("{e}"))?,
            Vec::new(),
        )
    };
    let mut bad = 0;
    for l in &lines {
        if l.is_valid() {
            println!("  OK   {}", l.to_text());
        } else {
            bad += 1;
            println!(
                "  BAD  {}  (checksum should be {:02X})",
                l.to_text(),
                l.expected_checksum()
            );
        }
    }
    for (label, why) in &skipped {
        println!("  skipped {label}: {why}");
    }
    println!("{} line(s), {bad} bad checksum(s)", lines.len());
    anyhow::ensure!(bad == 0, "{bad} As-Built line(s) fail their checksum");
    if let (Some(m), Some(out)) = (module, store_out) {
        let module = u16::from_str_radix(m.trim().trim_start_matches("0x"), 16)
            .ok()
            .filter(|&v| v <= 0xFFF)
            .ok_or_else(|| anyhow!("--module {m}: expected a hex request id like 726"))?;
        let blocks = asbuilt::blocks_by_did(module, &lines).map_err(|e| anyhow!("{e}"))?;
        anyhow::ensure!(!blocks.is_empty(), "no lines for module {module:03X}");
        let mut map = serde_json::Map::new();
        for (did, bytes) in &blocks {
            let hex: String = bytes.iter().map(|b| format!("{b:02X}")).collect();
            map.insert(format!("0x{did:04X}"), serde_json::Value::String(hex));
        }
        write_new(
            out,
            &serde_json::to_string_pretty(&serde_json::Value::Object(map))?,
        )?;
        println!(
            "Wrote {} block(s) of module {module:03X} to {}",
            blocks.len(),
            out.display()
        );
    }
    Ok(())
}

/// Dispatch the `coding` subcommand: load the def, obtain a transport from the
/// selected driver, wrap it in [`opentune_diag::coding::CoreDiag`] and run the op.
pub fn run_coding(reg: &Registry, action: CodingAction) -> Result<()> {
    use opentune_diag::coding::{read_coding, set, write_coding, CoreDiag, WriteOptions};

    let conn = match &action {
        CodingAction::Egs52Crc {
            input,
            crc,
            out,
            allow_unconfirmed,
        } => {
            use std::io::Write;
            let bytes =
                std::fs::read(input).with_context(|| format!("read {}", input.display()))?;
            let mut record: [u8; 42] = bytes
                .try_into()
                .map_err(|v: Vec<u8>| anyhow!("expected 42 coding bytes, got {}", v.len()))?;
            let crc = opentune_diag::coding::egs52::Crc16 {
                poly: crc.poly,
                init: crc.init,
                refin: crc.refin,
                refout: crc.refout,
                xorout: crc.xorout,
            };
            let (stored, expected) = crc.verify(&record);
            println!("{crc:x?} candidate (implemented, unconfirmed on a real EGS): stored {stored:#06x}, calculated {expected:#06x}");
            if let Some(path) = out {
                crc.recompute(&mut record, *allow_unconfirmed)
                    .map_err(anyhow::Error::msg)?;
                std::fs::File::create_new(path)
                    .with_context(|| format!("create {}", path.display()))?
                    .write_all(&record)?;
            } else {
                anyhow::ensure!(stored == expected, "candidate CRC mismatch");
            }
            return Ok(());
        }
        CodingAction::Asbuilt {
            input,
            module,
            store_out,
        } => return run_asbuilt_check(input, module.as_deref(), store_out.as_deref()),
        CodingAction::ImportCcf {
            xml,
            did,
            block,
            id,
            name,
            requires_security,
            out,
        } => {
            let did = u16::try_from(crate::util::parse_num(did)?)
                .map_err(|_| anyhow!("DID {did} does not fit in 16 bits"))?;
            let text =
                std::fs::read_to_string(xml).with_context(|| format!("read {}", xml.display()))?;
            let opts = opentune_diag::coding::ccf::CcfOptions {
                block: block.clone(),
                did,
                id: id.clone(),
                name: name.clone(),
                requires_security: *requires_security,
            };
            let imp = opentune_diag::coding::ccf::import_descriptor(&text, &opts)
                .map_err(|e| anyhow!("{e}"))?;
            write_new(out, &serde_json::to_string_pretty(&imp.def)?)?;
            println!(
                "Imported {} parameter(s) from block {block} onto DID 0x{did:04X} -> {}",
                imp.def.params.len(),
                out.display()
            );
            for s in &imp.skipped {
                println!("  skipped {}: {}", s.parameter, s.reason);
            }
            return Ok(());
        }
        CodingAction::Read { conn }
        | CodingAction::Decode { conn }
        | CodingAction::Set { conn, .. }
        | CodingAction::Write { conn, .. } => conn,
    };
    let def = load_coding_def(conn)?;
    let timeout = conn.timeout_ms;
    let mut drv = open_coding_driver(reg, conn)?;
    let transport = drv.diag().ok_or_else(|| {
        anyhow!(
            "driver '{}' does not expose a diagnostic transport for coding (try --driver mock --store <file>)",
            conn.driver
        )
    })?;
    let mut diag = CoreDiag::new(transport, timeout);

    match action {
        CodingAction::Egs52Crc { .. }
        | CodingAction::Asbuilt { .. }
        | CodingAction::ImportCcf { .. } => unreachable!("offline operation handled above"),
        CodingAction::Read { .. } => {
            let coding = read_coding(&mut diag, &def).map_err(|e| anyhow!("{e}"))?;
            println!("Coding for {} ({}):", def.name, def.id);
            print_coding_blocks(&coding);
        }
        CodingAction::Decode { .. } => {
            let coding = read_coding(&mut diag, &def).map_err(|e| anyhow!("{e}"))?;
            let params =
                opentune_diag::coding::decode(&def, &coding).map_err(|e| anyhow!("{e}"))?;
            println!("Decoded coding for {} ({}):", def.name, def.id);
            for p in params {
                println!("  {:<20} {:>6}  {}", p.name, p.value, p.label);
            }
        }
        CodingAction::Set { name, value, .. } => {
            let val = resolve_coding_value(&def, &name, &value)?;
            // Preview only: read fresh as the baseline, apply the edit, dry-run.
            let baseline = read_coding(&mut diag, &def).map_err(|e| anyhow!("{e}"))?;
            let desired = set(&def, &baseline, &name, val).map_err(|e| anyhow!("{e}"))?;
            let opts = WriteOptions {
                dry_run: true,
                ..Default::default()
            };
            let rep = write_coding(&mut diag, &def, &baseline, &desired, &opts)
                .map_err(|e| anyhow!("{e}"))?;
            println!("Planned change: {name} = {value}");
            print_coding_report(&rep);
        }
        CodingAction::Write {
            name,
            value,
            dry_run,
            ..
        } => {
            let val = resolve_coding_value(&def, &name, &value)?;
            let baseline = read_coding(&mut diag, &def).map_err(|e| anyhow!("{e}"))?;
            let desired = set(&def, &baseline, &name, val).map_err(|e| anyhow!("{e}"))?;
            let opts = WriteOptions {
                dry_run,
                ..Default::default()
            };
            let rep = write_coding(&mut diag, &def, &baseline, &desired, &opts)
                .map_err(|e| anyhow!("{e}"))?;
            print_coding_report(&rep);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::fast_log_config;

    #[test]
    fn fast_log_flags_validate_the_dynamic_range() {
        let cfg = fast_log_config(true, "0xF200", 32, Some("0x03")).unwrap();
        assert!(cfg.enabled);
        assert_eq!(cfg.first_did, 0xF200);
        assert_eq!(cfg.max_record_len, 32);
        assert_eq!(cfg.session, Some(0x03));
        assert!(!fast_log_config(false, "0xF3FC", 8, None).unwrap().enabled);
        // Outside 0xF200..=0xF3FF, not 16-bit, a zero record, a 2-byte session.
        assert!(fast_log_config(true, "0xF190", 32, None).is_err());
        assert!(fast_log_config(true, "0x1F200", 32, None).is_err());
        assert!(fast_log_config(true, "0xF200", 0, None).is_err());
        assert!(fast_log_config(true, "0xF200", 32, Some("0x103")).is_err());
    }
}
