//! Commands that talk to an ECU through a registry driver (`--driver`),
//! plus the backup-vault listing their reads and flashes archive into.
use crate::cli::{ConnectArgs, EngineTransport, UdsAction};
use crate::context::CliContext;
use crate::util::{noprogress, parse_num};
use anyhow::{anyhow, bail, Context, Result};
use opentune_core::protocol::engine_tp20;
use opentune_core::protocol::UdsClient;
use opentune_core::{EcuId, Interface, MemoryRegion};
use std::path::{Path, PathBuf};

/// `drivers`
pub fn drivers(ctx: &CliContext) -> Result<()> {
    println!("Available drivers:");
    for e in ctx.registry().list() {
        println!("  {:<12} {}", e.id, e.display_name);
    }
    Ok(())
}

/// `info`
pub fn info(ctx: &CliContext, conn: ConnectArgs) -> Result<()> {
    let mut drv = ctx.open_connect(&conn)?;
    let info = drv.info();
    println!("Interface : {} ({})", info.display_name, info.id);
    if let Some(mv) = drv.battery_millivolts()? {
        println!("Battery   : {:.2} V", mv as f64 / 1000.0);
    }
    let id = drv.read_ecu_id()?;
    println!("ECU       : {}", id.ecu_name.unwrap_or_else(|| "?".into()));
    if let Some(sw) = id.sw_number {
        println!("SW        : {sw}");
    }
    if let Some(hw) = id.hw_number {
        println!("HW        : {hw}");
    }
    if let Some(vin) = id.vin {
        println!("VIN       : {vin}");
    }
    drv.close()?;
    Ok(())
}

/// `read --plan` / `dump --plan`: open the driver, print the lines a read of
/// `region` would write (stdout, one per line; a summary on stderr) and close.
/// Nothing is read or archived.
fn print_plan(ctx: &CliContext, conn: &ConnectArgs, region: MemoryRegion) -> Result<()> {
    let mut drv = ctx.open_connect(conn)?;
    let lines = ctx.plan_read(drv.as_mut(), &conn.driver, region);
    drv.close()?;
    let lines = lines?;
    eprintln!(
        "Dry run: read of {} bytes @0x{:08X} via {} - {} line(s), nothing sent",
        region.length,
        region.address,
        conn.driver,
        lines.len()
    );
    for l in &lines {
        println!("{l}");
    }
    Ok(())
}

/// `read`
pub fn read(
    ctx: &CliContext,
    conn: ConnectArgs,
    addr: String,
    len: String,
    out: Option<PathBuf>,
    plan: bool,
    transport: EngineTransport,
) -> Result<()> {
    let region = MemoryRegion::new(parse_num(&addr)?, parse_num(&len)?);
    // The VW TP2.0 / KWP2000 engine path (readMemoryByAddress at 0x01). A real
    // EDC16 refuses this without SecurityAccess; the NRC surfaces honestly.
    if transport == EngineTransport::Tp20Kwp {
        if plan {
            bail!("--plan is not available for the TP2.0/KWP engine path");
        }
        let out = out.ok_or_else(|| anyhow!("--out is required"))?;
        return read_engine_tp20(ctx, &conn, region, &out);
    }
    if plan {
        return print_plan(ctx, &conn, region);
    }
    let out = out.ok_or_else(|| anyhow!("--out is required (or use --plan)"))?;
    let mut drv = ctx.open_connect(&conn)?;
    let data = drv.read_memory(region, &mut noprogress)?;
    std::fs::write(&out, &data)?;
    println!(
        "Read {} bytes from 0x{:08X} -> {}",
        data.len(),
        region.address,
        out.display()
    );
    drv.close()?;
    Ok(())
}

/// Open the driver a [`ConnectArgs`] names as a **VW TP2.0 / KWP2000 engine**
/// channel (logical address 0x01), the way the DSG/Haldex reads open theirs:
/// the adapter flags plus the implied `transport=tp20`, `tp20_addr=0x01`. The
/// ELM327 drivers (which cannot open TP2.0) are refused.
fn open_engine_tp20(ctx: &CliContext, conn: &ConnectArgs) -> Result<Box<dyn Interface>> {
    if let Some(why) = engine_tp20::tp20_refusal(&conn.driver) {
        bail!("{why}");
    }
    let cfg = engine_tp20::engine_connect_config(conn.config()?).map_err(|e| anyhow!(e))?;
    let drv = ctx.open_driver(&conn.driver, &cfg, conn.seedkey.as_deref())?;
    if !drv.capabilities().vwtp20 {
        bail!(
            "driver '{}' does not report VW TP2.0 support in this build",
            conn.driver
        );
    }
    Ok(drv)
}

/// Read `region` over the engine TP2.0/KWP channel with readMemoryByAddress.
fn read_engine_tp20(
    ctx: &CliContext,
    conn: &ConnectArgs,
    region: MemoryRegion,
    out: &Path,
) -> Result<()> {
    let mut drv = open_engine_tp20(ctx, conn)?;
    let res = {
        let t = drv
            .diag()
            .ok_or_else(|| anyhow!("driver '{}' exposes no diagnostic transport", conn.driver))?;
        let mut r = engine_tp20::EngineReader::start(t, Some(engine_tp20::KWP_SESSION), 5000);
        r.read_memory(region.address, region.length)
    };
    let _ = drv.close();
    let data = res.map_err(|e| {
        anyhow!(
            "engine TP2.0/KWP read of {} byte(s) @0x{:06X}: {e}",
            region.length,
            region.address
        )
    })?;
    std::fs::write(out, &data)?;
    println!(
        "Read {} bytes from 0x{:06X} over VW TP2.0 / KWP2000 (engine 0x01) -> {}",
        data.len(),
        region.address,
        out.display()
    );
    Ok(())
}

/// `flash`
#[allow(clippy::too_many_arguments)]
pub fn flash(
    ctx: &CliContext,
    conn: ConnectArgs,
    addr: String,
    data: PathBuf,
    min_mv: u32,
    vault: PathBuf,
    resume: Option<PathBuf>,
    transcript: Option<PathBuf>,
    chunk_size: usize,
) -> Result<()> {
    let mut drv = ctx.open_connect(&conn)?;
    let bytes = std::fs::read(&data).with_context(|| format!("read {}", data.display()))?;
    let region = MemoryRegion::new(parse_num(&addr)?, bytes.len() as u32);
    // Capture ECU identity up front so the archived backup is labelled.
    let id = drv.read_ecu_id().unwrap_or_default();
    let safety = opentune_flashing::flash::SafetyConfig {
        min_millivolts: min_mv,
        chunk_size,
        ..Default::default()
    };
    let report = if let Some(state) = resume.as_ref() {
        // Resumable, chunked, checkpointed flash with a session transcript.
        let mut tr = opentune_flashing::flash::Transcript::new();
        let rep = opentune_flashing::flash::flash_calibration_resumable_logged(
            drv.as_mut(),
            region,
            &bytes,
            &safety,
            state,
            &mut tr,
            &mut noprogress,
        )
        .map_err(|e| anyhow!("flash: {e}"))?;
        let backup_path = if !rep.backup.is_empty() {
            opentune_flashing::flash::vault::save_backup(&vault, &id, region, &rep.backup).ok()
        } else {
            None
        };
        let written = match (&transcript, &backup_path) {
            (Some(dir), _) => tr.write(dir, "flash").ok(),
            (None, Some(bp)) => tr.write_next_to(bp).ok(),
            (None, None) => tr.write(&vault, "flash").ok(),
        };
        if let Some(bp) = &backup_path {
            println!("Pre-flash backup archived: {}", bp.display());
        }
        if let Some((log, jsonl)) = written {
            println!(
                "Session transcript: {} / {}",
                log.display(),
                jsonl.display()
            );
        }
        rep
    } else {
        let rep = opentune_flashing::flash::flash_calibration(
            drv.as_mut(),
            region,
            &bytes,
            &safety,
            &mut noprogress,
        )
        .map_err(|e| anyhow!("flash: {e}"))?;
        // Persist the pre-flash backup — the safety net if the write is bad.
        if !rep.backup.is_empty() {
            match opentune_flashing::flash::vault::save_backup(&vault, &id, region, &rep.backup) {
                Ok(p) => println!("Pre-flash backup archived: {}", p.display()),
                Err(e) => eprintln!(
                    "WARNING: could not archive backup to {}: {e}",
                    vault.display()
                ),
            }
        }
        rep
    };
    println!(
        "Flashed {} bytes @0x{:08X} — backup {} bytes, verified={}",
        report.bytes_written,
        region.address,
        report.backup.len(),
        report.verified
    );
    drv.close()?;
    Ok(())
}

/// `dump`
pub fn dump(
    ctx: &CliContext,
    conn: ConnectArgs,
    addr: String,
    len: String,
    vault: PathBuf,
    plan: bool,
) -> Result<()> {
    let region = MemoryRegion::new(parse_num(&addr)?, parse_num(&len)?);
    if plan {
        return print_plan(ctx, &conn, region);
    }
    let mut drv = ctx.open_connect(&conn)?;
    let id = drv.read_ecu_id().unwrap_or_default();
    let data = drv.read_memory(region, &mut noprogress)?;
    let path = opentune_flashing::flash::vault::save_backup(&vault, &id, region, &data)
        .map_err(|e| anyhow!("vault: {e}"))?;
    println!(
        "Dumped {} bytes @0x{:08X} -> {}",
        data.len(),
        region.address,
        path.display()
    );
    drv.close()?;
    Ok(())
}

/// `identify`
pub fn identify(
    ctx: &CliContext,
    conn: ConnectArgs,
    transport: EngineTransport,
    ecudefs: PathBuf,
    catalog: Option<PathBuf>,
) -> Result<()> {
    // Acquire the identity over the requested transport. `auto` tries
    // UDS/ISO-TP first and, when that yields nothing on a TP2.0-capable
    // adapter, falls back to KWP2000 over VW TP2.0 at the engine address 0x01
    // (an EDC16-era VAG engine does not answer UDS at all). The engine path
    // prints its own detail block, so `printed` suppresses the generic one.
    let (id, printed) = match transport {
        EngineTransport::Uds => {
            let mut drv = ctx.open_connect(&conn)?;
            let id = drv.read_ecu_id()?;
            drv.close()?;
            (id, false)
        }
        EngineTransport::Tp20Kwp => (engine_identify(ctx, &conn)?, true),
        EngineTransport::Auto => {
            let uds = match ctx.open_connect(&conn) {
                Ok(mut drv) => {
                    let r = drv.read_ecu_id();
                    let _ = drv.close();
                    r.ok()
                }
                Err(_) => None,
            };
            match uds {
                Some(id) if engine_tp20::uds_identity_answered(&id) => (id, false),
                other => {
                    if engine_tp20::tp20_refusal(&conn.driver).is_none() {
                        eprintln!(
                            "UDS/ISO-TP identify got no usable answer; trying VW TP2.0 / \
                             KWP2000 engine (logical address 0x01)"
                        );
                        (engine_identify(ctx, &conn)?, true)
                    } else {
                        // The adapter cannot open TP2.0: keep the UDS result.
                        (other.unwrap_or_default(), false)
                    }
                }
            }
        }
    };
    if !printed {
        println!("Reported identity:");
        if let Some(v) = &id.ecu_name {
            println!("  ECU name : {v}");
        }
        if let Some(v) = &id.hw_number {
            println!("  HW/part  : {v}");
        }
        if let Some(v) = &id.sw_number {
            println!("  SW number: {v}");
        }
        if let Some(v) = &id.supplier {
            println!("  Supplier : {v}");
        }
        if let Some(v) = &id.vin {
            println!("  VIN      : {v}");
        }
    }
    let defs = opentune_core::ecudef::load_dir(&ecudefs).unwrap_or_default();
    match opentune_core::ecudef::match_ecu(&defs, &id) {
        Some(d) => println!(
            "\nMatched definition: {} ({}) — protocol {:?}, checksum {:?}, seedkey {:?}",
            d.id, d.name, d.protocol, d.checksum, d.seedkey
        ),
        None => println!("\nNo exact definition match in {}", ecudefs.display()),
    }
    if let Some(cat) = catalog {
        let entries = opentune_core::catalog::load_catalog(&cat).unwrap_or_default();
        let hits = opentune_core::catalog::match_catalog(&entries, &id);
        if hits.is_empty() {
            println!("No catalog candidates.");
        } else {
            println!("Catalog candidates:");
            for h in hits.iter().take(10) {
                println!(
                    "  {} {} [{}] {}",
                    h.make,
                    h.models.join("/"),
                    h.family.clone().unwrap_or_default(),
                    h.source.clone().unwrap_or_default()
                );
            }
        }
    }
    // The mock driver serves a file: recognise the image itself too.
    if let (true, Some(file)) = (conn.driver == "mock", &conn.file) {
        if let Ok(bytes) = std::fs::read(file) {
            let ctx = opentune_diag::scan::ScanContext {
                catalog: Vec::new(),
                ecudefs: defs.clone(),
            };
            let root = file.parent().unwrap_or_else(|| std::path::Path::new("."));
            let rec = opentune_diag::scan::scan_file(&ctx, root, file, &bytes);
            println!("\nOffline image recognition:");
            for l in opentune_diag::scan::describe(&rec) {
                println!("  {l}");
            }
        }
    }
    Ok(())
}

/// Identify the engine over VW TP2.0 / KWP2000 (logical address 0x01): print a
/// detail block (part number, software, component, hardware number, coding)
/// and return the identity mapped onto the generic [`EcuId`] for the
/// definition/catalog match. Reuses the core KWP client and the shared VAG-9B
/// decoder; no module-map file is needed.
fn engine_identify(ctx: &CliContext, conn: &ConnectArgs) -> Result<EcuId> {
    let mut drv = open_engine_tp20(ctx, conn)?;
    let (session_error, rep) = {
        let t = drv
            .diag()
            .ok_or_else(|| anyhow!("driver '{}' exposes no diagnostic transport", conn.driver))?;
        let mut r = engine_tp20::EngineReader::start(
            t,
            Some(engine_tp20::KWP_SESSION),
            engine_tp20::DEFAULT_ID_TIMEOUT_MS,
        );
        let rep = r.identify(&engine_tp20::DEFAULT_ID_OPTIONS);
        (r.session_error, rep)
    };
    let _ = drv.close();
    println!("Reported identity (VW TP2.0 / KWP2000, engine 0x01):");
    if let Some(e) = &session_error {
        println!(
            "  session 0x{:02X}: {e} (continuing)",
            engine_tp20::KWP_SESSION
        );
    }
    if let Some(i) = &rep.identity {
        if !i.part_number.is_empty() {
            println!("  part number : {}", i.part_number);
        }
        if !i.sw_version.is_empty() {
            println!("  software    : {}", i.sw_version);
        }
        if !i.component.is_empty() {
            println!("  component   : {}", i.component);
        }
        if let Some(h) = &i.hardware_number {
            println!("  hardware    : {h}");
        }
        if let Some(n) = &i.system_name {
            println!("  system name : {n}");
        }
        if !i.coding_hex.is_empty() {
            println!("  coding      : {} (unverified split)", i.coding_hex);
        }
    }
    for e in &rep.errors {
        println!("  1A {:02X}: not available ({})", e.option, e.error);
    }
    if !rep.responded() {
        bail!("the engine did not answer any KWP2000 identification request over VW TP2.0 (0x01)");
    }
    Ok(engine_tp20::engine_ecu_id(&rep))
}

/// `uds <action>`: generic UDS services over the adapter.
pub fn uds(ctx: &CliContext, action: UdsAction) -> Result<()> {
    match action {
        UdsAction::ReadDid {
            conn,
            dids,
            timeout_ms,
            json,
        } => uds_read_did(ctx, conn, &dids, timeout_ms, json),
    }
}

/// Parse a DID argument: hex, with or without a `0x` prefix (`F190`, `0xF190`).
fn parse_did(s: &str) -> Result<u16> {
    let t = s.trim();
    let hex = t
        .strip_prefix("0x")
        .or_else(|| t.strip_prefix("0X"))
        .unwrap_or(t);
    u16::from_str_radix(hex, 16).map_err(|_| anyhow!("invalid DID '{s}' (expected hex, e.g. F190)"))
}

/// Render bytes as a printable-ASCII string, non-printable bytes as `.`.
fn ascii_render(raw: &[u8]) -> String {
    raw.iter()
        .map(|&b| {
            if (0x20..=0x7E).contains(&b) {
                b as char
            } else {
                '.'
            }
        })
        .collect()
}

/// `uds read-did <DID>…`: read arbitrary ReadDataByIdentifier (0x22) DIDs over
/// the adapter and print each one's raw bytes + ASCII. Read-only. Reuses the
/// adapter-open pattern of `identify` ([`CliContext::open_connect`], so
/// `--tx-id`/`--rx-id` pick the module) and the core [`UdsClient`].
fn uds_read_did(
    ctx: &CliContext,
    conn: ConnectArgs,
    dids: &[String],
    timeout_ms: u64,
    json: bool,
) -> Result<()> {
    // Parse every DID before opening anything, so a typo fails cleanly.
    let parsed: Vec<u16> = dids.iter().map(|s| parse_did(s)).collect::<Result<_>>()?;

    let mut drv = ctx.open_connect(&conn)?;
    let transport = drv.diag().ok_or_else(|| {
        anyhow!(
            "driver '{}' does not expose a diagnostic transport (try --driver vcar)",
            conn.driver
        )
    })?;
    let mut uds = UdsClient::new(transport);
    uds.timeout_ms = timeout_ms;

    // (did, Ok(bytes) | Err(reason)).
    let mut results: Vec<(u16, std::result::Result<Vec<u8>, String>)> =
        Vec::with_capacity(parsed.len());
    for did in parsed {
        let r = uds.read_data_by_id(did).map_err(|e| e.to_string());
        results.push((did, r));
    }
    let _ = drv.close();

    if json {
        let items: Vec<serde_json::Value> = results
            .iter()
            .map(|(did, r)| match r {
                Ok(bytes) => serde_json::json!({
                    "did": format!("0x{did:04X}"),
                    "ok": true,
                    "raw": bytes.iter().map(|b| format!("{b:02X}")).collect::<String>(),
                    "ascii": ascii_render(bytes),
                }),
                Err(e) => serde_json::json!({
                    "did": format!("0x{did:04X}"),
                    "ok": false,
                    "error": e,
                }),
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::Value::Array(items))
                .context("serialise DID results")?
        );
        return Ok(());
    }

    for (did, r) in &results {
        match r {
            Ok(bytes) => {
                let hex: String = bytes
                    .iter()
                    .map(|b| format!("{b:02X} "))
                    .collect::<String>();
                println!(
                    "DID 0x{did:04X}: {} byte(s)  {}  \"{}\"",
                    bytes.len(),
                    hex.trim_end(),
                    ascii_render(bytes)
                );
            }
            Err(e) => println!("DID 0x{did:04X}: {e}"),
        }
    }
    Ok(())
}

/// `vault`
pub fn vault(dir: PathBuf, verify: bool) -> Result<()> {
    if !dir.is_dir() {
        return Err(anyhow!("vault directory not found: {}", dir.display()));
    }
    let mut metas: Vec<PathBuf> = std::fs::read_dir(&dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().map(|x| x == "meta").unwrap_or(false))
        .collect();
    metas.sort();
    if metas.is_empty() {
        println!("No backups in {}", dir.display());
        return Ok(());
    }
    println!("{} backup(s) in {}:", metas.len(), dir.display());
    for meta in &metas {
        let txt = std::fs::read_to_string(meta).unwrap_or_default();
        let field = |k: &str| -> String {
            txt.lines()
                .find_map(|l| l.split_once('=').filter(|(key, _)| key.trim() == k))
                .map(|(_, v)| v.trim().to_string())
                .unwrap_or_default()
        };
        let bin = meta.with_extension("bin");
        let name = bin
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let sw = field("sw_number");
        let addr = field("address");
        let len = field("length");
        let stored_crc = field("crc32");
        let mut status = String::new();
        if verify {
            status = match std::fs::read(&bin) {
                Ok(data) => {
                    let got = format!("0x{:08X}", opentune_checksum::crc32(&data));
                    if got.eq_ignore_ascii_case(&stored_crc) {
                        "  [OK]".into()
                    } else {
                        format!("  [MISMATCH got {got}]")
                    }
                }
                Err(_) => "  [.bin missing]".into(),
            };
        }
        println!(
            "  {:<40} sw={:<12} @{} {} bytes crc={}{}",
            name, sw, addr, len, stored_crc, status
        );
    }
    Ok(())
}
