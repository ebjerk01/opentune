//! `opentune controller`: drivetrain controller definitions (TCU, AWD) —
//! list, show, validate, match a part number, decode a CAN log with a
//! definition's broadcast frame sets (offline), and watch a live bus with them
//! (receive-only: the adapter's CAN monitor, listen-only where it allows).
use anyhow::{anyhow, bail, Context, Result};
use opentune_core::{CanMonitor, Registry};
use opentune_drivetrain::ctrldef::decode::{
    fmt_num, summarize, RawFrame, SignalStats, Summarizer, Summary,
};
use opentune_drivetrain::ctrldef::{
    load_dir, ControllerDef, DecodedFrame, Decoder, LinkContext, LiveSource, Severity, Value,
};
use opentune_drivetrain::haldex::canlog::parse_log;
use opentune_telemetry::candump::{format_for_path, monitor_opts, FrameWriter};
use std::collections::BTreeMap;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(clap::Subcommand)]
pub enum ControllerAction {
    /// List the controller definitions in a directory.
    List {
        /// Directory of controller definitions.
        #[arg(long, default_value = "ctrldefs")]
        dir: PathBuf,
        /// JSON output.
        #[arg(long)]
        json: bool,
    },
    /// Show one definition: identity, links, diagnostics, CAN frame sets,
    /// live channels, tables, gear ratios, safety notes and sources.
    Show {
        /// Definition id, a part number / gearbox code it matches, or a path.
        def: String,
        /// Directory of controller definitions.
        #[arg(long, default_value = "ctrldefs")]
        dir: PathBuf,
        /// Also list every signal of every frame.
        #[arg(long)]
        signals: bool,
        /// JSON output (the definition itself).
        #[arg(long)]
        json: bool,
    },
    /// Validate definitions (structure, honesty and link rules; see
    /// docs/CONTROLLER-DEFS.md). Exits non-zero on any error.
    Validate {
        /// A definition file or a directory of them.
        #[arg(default_value = "ctrldefs")]
        path: PathBuf,
        /// ECU-definition directory the `ecudefs` links resolve against.
        #[arg(long, default_value = "ecudefs")]
        ecudefs: PathBuf,
        /// Database unit directory the `units` links resolve against.
        #[arg(long, default_value = "database/units")]
        units: PathBuf,
        /// Also print warnings.
        #[arg(long)]
        warnings: bool,
    },
    /// Which definitions match a part number, software number or gearbox code.
    Match {
        /// The value to match (e.g. 0AY907554C, 02E300042M, 722.6).
        value: String,
        /// Directory of controller definitions.
        #[arg(long, default_value = "ctrldefs")]
        dir: PathBuf,
    },
    /// Decode a CAN log (candump, OpenTune CSV, SavvyCAN CSV or Vector ASC) with a
    /// definition's frame sets: per-frame signal ranges, live channels,
    /// optionally every frame. Offline; nothing is transmitted.
    Decode {
        /// Definition id, a part number / gearbox code it matches, or a path.
        def: String,
        /// The log file.
        log: PathBuf,
        /// Frame set (e.g. egs51, pq, mqb). Needed when sets share ids.
        #[arg(long)]
        bus: Option<String>,
        /// Directory of controller definitions.
        #[arg(long, default_value = "ctrldefs")]
        dir: PathBuf,
        /// Also print every decoded frame.
        #[arg(long)]
        frames: bool,
        /// JSON output.
        #[arg(long)]
        json: bool,
    },
    /// Watch a live bus with a definition's frame sets: receive-only through
    /// the driver's CAN monitor (listen-only where the adapter allows), decoded
    /// as frames arrive. Prints the latest value of every signal each
    /// `--interval` and a summary at the end; `--out` also records the raw
    /// traffic. Never transmits. Runs until `--duration` or Ctrl-C.
    Watch {
        /// Definition id, a part number / gearbox code it matches, or a path.
        def: String,
        /// Driver id (see `drivers`): socketcan, gsusb, slcan, elm327obd,
        /// efp02c, openport2 (receive-only), or mock (synthetic traffic).
        #[arg(long)]
        driver: String,
        /// CAN interface (socketcan, gsusb) or serial device (slcan, ELM327,
        /// openport2).
        #[arg(long)]
        port: Option<String>,
        /// Serial baud of the adapter link.
        #[arg(long)]
        baud: Option<String>,
        /// CAN bitrate in bit/s (default: the frame set's).
        #[arg(long)]
        bitrate: Option<u32>,
        /// Frame set (e.g. customcan, egs51). Needed when sets share ids.
        #[arg(long)]
        bus: Option<String>,
        /// Directory of controller definitions.
        #[arg(long, default_value = "ctrldefs")]
        dir: PathBuf,
        /// Stop after this many seconds (default: until Ctrl-C).
        #[arg(long)]
        duration: Option<f64>,
        /// Seconds between snapshots of the latest values (0 = none).
        #[arg(long, default_value_t = 1.0)]
        interval: f64,
        /// Print every decoded frame as it arrives instead of snapshots.
        #[arg(long)]
        frames: bool,
        /// Also record every received frame (all ids) to this log: candump,
        /// or CSV / ASC by extension.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Extra driver option `KEY=VALUE` (repeatable), e.g.
        /// `listen_only=require`.
        #[arg(long = "opt", value_name = "KEY=VALUE")]
        opts: Vec<String>,
        /// Final summary as JSON.
        #[arg(long)]
        json: bool,
    },
}

pub fn run(reg: &Registry, action: ControllerAction) -> Result<()> {
    match action {
        ControllerAction::List { dir, json } => list(&dir, json),
        ControllerAction::Show {
            def,
            dir,
            signals,
            json,
        } => show(&resolve(&def, &dir)?, signals, json),
        ControllerAction::Validate {
            path,
            ecudefs,
            units,
            warnings,
        } => validate(&path, &ecudefs, &units, warnings),
        ControllerAction::Match { value, dir } => match_value(&value, &dir),
        ControllerAction::Decode {
            def,
            log,
            bus,
            dir,
            frames,
            json,
        } => decode(&resolve(&def, &dir)?, &log, bus.as_deref(), frames, json),
        ControllerAction::Watch {
            def,
            driver,
            port,
            baud,
            bitrate,
            bus,
            dir,
            duration,
            interval,
            frames,
            out,
            opts,
            json,
        } => watch(
            reg,
            &resolve(&def, &dir)?,
            WatchArgs {
                driver,
                port,
                baud,
                bitrate,
                bus,
                duration,
                interval,
                frames,
                out,
                opts,
                json,
            },
        ),
    }
}

fn load(dir: &Path) -> Result<Vec<ControllerDef>> {
    Ok(load_dir(dir)
        .map_err(|e| anyhow!("{e}"))?
        .into_iter()
        .map(|(_, d)| d)
        .collect())
}

/// A path, an id, or a value exactly one definition matches.
fn resolve(key: &str, dir: &Path) -> Result<ControllerDef> {
    let p = Path::new(key);
    if key.ends_with(".json") && p.is_file() {
        let text = std::fs::read_to_string(p).with_context(|| format!("read {key}"))?;
        return ControllerDef::from_json(&text).map_err(|e| anyhow!("{key}: {e}"));
    }
    let defs = load(dir)?;
    if let Some(d) = defs.iter().find(|d| d.id == key) {
        return Ok(d.clone());
    }
    let hits: Vec<&ControllerDef> = defs.iter().filter(|d| d.matches(key)).collect();
    match hits.as_slice() {
        [one] => Ok((*one).clone()),
        [] => bail!(
            "no controller definition '{key}' in {} (ids: {})",
            dir.display(),
            defs.iter()
                .map(|d| d.id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
        many => bail!(
            "'{key}' matches several definitions: {}; give the id",
            many.iter()
                .map(|d| d.id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn list(dir: &Path, json: bool) -> Result<()> {
    let defs = load(dir)?;
    if json {
        let v: Vec<_> = defs
            .iter()
            .map(|d| {
                serde_json::json!({
                    "id": d.id, "name": d.name, "kind": d.kind.as_str(), "family": d.family,
                    "validation": d.validation.as_str(),
                    "buses": d.buses.iter().map(|b| &b.name).collect::<Vec<_>>(),
                    "ecudefs": d.ecudefs,
                })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&v)?);
        return Ok(());
    }
    println!(
        "{:<26} {:<5} {:<20} {:<18} {:<14} ECUDEFS",
        "ID", "KIND", "FAMILY", "VALIDATION", "CAN SETS"
    );
    for d in &defs {
        let sets = d
            .buses
            .iter()
            .map(|b| b.name.as_str())
            .collect::<Vec<_>>()
            .join(",");
        println!(
            "{:<26} {:<5} {:<20} {:<18} {:<14} {}",
            d.id,
            d.kind.as_str(),
            d.family,
            d.validation.as_str(),
            if sets.is_empty() { "-".into() } else { sets },
            if d.ecudefs.is_empty() {
                "-".into()
            } else {
                d.ecudefs.join(",")
            }
        );
    }
    println!("{} definition(s)", defs.len());
    Ok(())
}

fn hex_opt(v: Option<u32>) -> String {
    v.map(|v| format!("0x{v:X}")).unwrap_or_else(|| "-".into())
}

fn show(d: &ControllerDef, signals: bool, json: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(d)?);
        return Ok(());
    }
    println!("{} — {}", d.id, d.name);
    println!(
        "  kind {}  maker {}  family {}  validation {}",
        d.kind.as_str(),
        d.maker,
        d.family,
        d.validation.as_str()
    );
    if !d.vehicles.is_empty() {
        println!("  vehicles: {}", d.vehicles.join("; "));
    }
    let id = &d.identify;
    println!(
        "  identify: parts [{}] sw [{}] codes [{}]",
        id.part_numbers.join(", "),
        id.sw_numbers.join(", "),
        id.gearbox_codes.join(", ")
    );
    if !d.ecudefs.is_empty() || !d.units.is_empty() {
        println!(
            "  links: ecudefs [{}] units [{}]",
            d.ecudefs.join(", "),
            d.units.join(", ")
        );
    }
    println!(
        "  checksum: {}",
        d.checksum
            .as_deref()
            .unwrap_or("- (or in the linked ecudefs)")
    );
    if let Some(f) = &d.flash {
        println!("  flash: size {} bytes, read {:?}", f.size, f.full_read);
        for r in &f.regions {
            println!(
                "    {:<12} 0x{:X} +0x{:X}{}",
                r.name,
                r.region.address,
                r.region.length,
                if r.writable { " writable" } else { "" }
            );
        }
    }
    if !d.notes.is_empty() {
        println!("\n  {}", d.notes);
    }
    if !d.diagnostics.is_empty() {
        println!("\nDiagnostics:");
        for c in &d.diagnostics {
            let mut addr = format!("tx {} rx {}", hex_opt(c.tx_id), hex_opt(c.rx_id));
            if let Some(a) = c.tp20_address {
                addr = format!("TP2.0 address 0x{a:02X}, answer on {}", hex_opt(c.rx_id));
            }
            println!(
                "  {:<10} {:?}/{:?} {} bit/s, {addr} [{}]",
                c.name,
                c.transport,
                c.layer,
                c.bitrate,
                c.validation.as_str()
            );
        }
    }
    for b in &d.buses {
        println!(
            "\nCAN set '{}' — {} ({} bit/s, {} frames)",
            b.name,
            b.description,
            b.bitrate,
            b.frames.len()
        );
        for f in &b.frames {
            println!(
                "  0x{:03X} {:<18} from {:<14} {} signal(s){}",
                f.id,
                f.name,
                f.sender,
                f.signals.len(),
                f.validation
                    .map(|v| format!(" [{}]", v.as_str()))
                    .unwrap_or_default()
            );
            if signals {
                for s in &f.signals {
                    println!(
                        "      {:<34} {:?} start {:>2} len {:>2} {:<6} {}",
                        s.name, s.byte_order, s.start, s.len, s.unit, s.notes
                    );
                }
            }
        }
    }
    if !d.live.is_empty() {
        println!("\nLive channels:");
        for l in &d.live {
            let src = match &l.source {
                LiveSource::CanSignal { bus, frame, signal } => {
                    format!("CAN {bus}/{frame}.{signal}")
                }
                LiveSource::KwpMeasuringBlock { group, cell } => {
                    format!("KWP 0x21 group {group} cell {cell}")
                }
                LiveSource::UdsDid { did, byte, len, .. } => {
                    format!("UDS 0x22 0x{did:04X} byte {byte} len {len}")
                }
                LiveSource::KwpLocalId {
                    local_id,
                    byte,
                    len,
                    ..
                } => {
                    format!(
                        "KWP 0x21 0x{local_id:02X} byte {byte} len {len} (candidate, unverified)"
                    )
                }
            };
            println!("  {:<28} {:<6} {src}", l.name, l.unit);
        }
    }
    if !d.adaptations.is_empty() {
        println!("\nAdaptations:");
        for a in &d.adaptations {
            println!(
                "  {:<28} {:?} {}{} [{}]",
                a.name,
                a.kind,
                if a.service.is_empty() {
                    "(service not public)"
                } else {
                    &a.service
                },
                if a.writes { " WRITES" } else { "" },
                a.validation.as_str()
            );
        }
    }
    if !d.tables.is_empty() {
        println!("\nTables:");
        for t in &d.tables {
            let axis = |a: &opentune_drivetrain::ctrldef::TableAxis| -> String {
                let pts = if !a.values.is_empty() {
                    a.values
                        .iter()
                        .map(|v| fmt_num(*v))
                        .collect::<Vec<_>>()
                        .join(" ")
                } else if !a.labels.is_empty() {
                    a.labels.join(" ")
                } else {
                    a.derived.clone()
                };
                format!("{} [{}] {}", a.name, a.unit, pts)
            };
            println!(
                "  {:<34} {:?} {}x{} {} ({:?}){}",
                t.name,
                t.role,
                t.rows,
                t.cols,
                t.unit,
                t.confidence,
                if t.profiles.is_empty() {
                    String::new()
                } else {
                    format!(" profiles {}", t.profiles.join(","))
                }
            );
            println!("      x: {}", axis(&t.x_axis));
            if let Some(y) = &t.y_axis {
                println!("      y: {}", axis(y));
            }
        }
    }
    if !d.gearsets.is_empty() {
        println!("\nGear ratios:");
        for g in &d.gearsets {
            let gears: Vec<String> = g
                .gears
                .iter()
                .map(|x| format!("{} {}", x.gear, fmt_num(x.ratio)))
                .collect();
            println!("  {:<36} {}", g.name, gears.join("  "));
        }
    }
    println!("\nSafety:");
    for s in &d.safety {
        println!("  - {s}");
    }
    println!("\nSources:");
    for s in &d.sources {
        println!("  - {} ({}): {}", s.title, s.license, s.used_for);
    }
    Ok(())
}

fn link_context(ecudefs: &Path, units: &Path) -> Result<LinkContext> {
    let ecudefs = if ecudefs.is_dir() {
        opentune_core::ecudef::load_dir(ecudefs)
            .map_err(|e| anyhow!("{}: {e}", ecudefs.display()))?
    } else {
        Vec::new()
    };
    let mut unit_ids = Vec::new();
    if units.is_dir() {
        for e in std::fs::read_dir(units)? {
            let p = e?.path();
            if p.extension().and_then(|s| s.to_str()) == Some("json") {
                let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&p)?)
                    .with_context(|| format!("parse {}", p.display()))?;
                if let Some(id) = v["id"].as_str() {
                    unit_ids.push(id.to_string());
                }
            }
        }
    }
    Ok(LinkContext {
        ecudefs,
        unit_ids,
        checksum_ids: opentune_checksum::algorithms()
            .into_iter()
            .map(|a| a.id.to_string())
            .collect(),
    })
}

fn validate(path: &Path, ecudefs: &Path, units: &Path, warnings: bool) -> Result<()> {
    let files: Vec<(PathBuf, ControllerDef)> = if path.is_dir() {
        load_dir(path).map_err(|e| anyhow!("{e}"))?
    } else {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
        vec![(
            path.to_path_buf(),
            ControllerDef::from_json(&text).map_err(|e| anyhow!("{}: {e}", path.display()))?,
        )]
    };
    let ctx = link_context(ecudefs, units)?;
    let (mut errors, mut warns) = (0usize, 0usize);
    for (p, d) in &files {
        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        let issues: Vec<_> = d
            .validate()
            .into_iter()
            .chain(d.validate_filename(stem))
            .chain(d.validate_links(&ctx))
            .collect();
        let e = issues
            .iter()
            .filter(|i| i.severity == Severity::Error)
            .count();
        let w = issues.len() - e;
        errors += e;
        warns += w;
        println!(
            "{:<34} {}",
            p.display(),
            if e > 0 {
                format!("{e} error(s), {w} warning(s)")
            } else if w > 0 {
                format!("ok ({w} warning(s))")
            } else {
                "ok".into()
            }
        );
        for i in &issues {
            if i.severity == Severity::Error || warnings {
                println!("    {i}");
            }
        }
    }
    println!(
        "{} definition(s): {errors} error(s), {warns} warning(s)",
        files.len()
    );
    if errors > 0 {
        bail!("{errors} validation error(s)");
    }
    Ok(())
}

fn match_value(value: &str, dir: &Path) -> Result<()> {
    let defs = load(dir)?;
    let hits: Vec<&ControllerDef> = defs.iter().filter(|d| d.matches(value)).collect();
    if hits.is_empty() {
        println!("no controller definition matches '{value}'");
    }
    for d in hits {
        println!("{:<26} {}", d.id, d.name);
    }
    Ok(())
}

fn stats_text(s: &SignalStats, unit: &str) -> String {
    let mut out = String::new();
    if let (Some(lo), Some(hi)) = (s.min, s.max) {
        out = format!("{} .. {} {unit}", fmt_num(lo), fmt_num(hi));
    }
    if !s.counts.is_empty() {
        let mut c: Vec<(&String, &u64)> = s.counts.iter().collect();
        c.sort_by(|a, b| b.1.cmp(a.1));
        let parts: Vec<String> = c.iter().take(6).map(|(k, n)| format!("{k} x{n}")).collect();
        if !out.is_empty() {
            out.push_str(", ");
        }
        out.push_str(&parts.join(", "));
        if c.len() > 6 {
            out.push_str(&format!(", +{} more", c.len() - 6));
        }
    }
    if let Some(last) = &s.last {
        out.push_str(&format!("  last {last}"));
    }
    if s.invalid > 0 {
        out.push_str(&format!("  ({} n/a)", s.invalid));
    }
    out
}

fn decode(
    d: &ControllerDef,
    log: &Path,
    bus: Option<&str>,
    frames: bool,
    json: bool,
) -> Result<()> {
    if d.buses.is_empty() {
        bail!("{} defines no CAN frame sets to decode with", d.id);
    }
    let bus = bus
        .map(str::to_string)
        .or_else(|| (d.buses.len() == 1).then(|| d.buses[0].name.clone()));
    let dec = Decoder::new(d, bus.as_deref()).map_err(|e| anyhow!(e))?;
    let text = std::fs::read_to_string(log).with_context(|| format!("read {}", log.display()))?;
    let parsed = parse_log(&text);
    let label = bus.clone().unwrap_or_else(|| "all".into());
    let (summary, decoded) = summarize(
        &dec,
        &label,
        parsed.frames.iter().map(|f| RawFrame {
            ts: f.ts,
            id: f.id,
            extended: f.extended,
            data: &f.data,
        }),
    );
    if json {
        let v = serde_json::json!({
            "bad_lines": parsed.bad_lines,
            "summary": summary,
            "frames": if frames { serde_json::to_value(&decoded)? } else { serde_json::Value::Null },
        });
        println!("{}", serde_json::to_string_pretty(&v)?);
        return Ok(());
    }
    if frames {
        for (ts, f) in &decoded {
            println!("{}", frame_line(*ts, f));
        }
        println!();
    }
    print_summary(d, &label, bus.as_deref(), &summary, parsed.bad_lines);
    Ok(())
}

/// `name=value unit` for each signal of a decoded frame.
fn signals_text(f: &DecodedFrame) -> String {
    f.signals
        .iter()
        .map(|s| match &s.value {
            Value::Number(_) if !s.unit.is_empty() && s.unit != "raw" => {
                format!("{}={} {}", s.name, s.value, s.unit)
            }
            _ => format!("{}={}", s.name, s.value),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// One decoded frame as a line: timestamp, id, frame name, signals.
fn frame_line(ts: Option<f64>, f: &DecodedFrame) -> String {
    let ts = ts.map(|t| format!("{t:.6}")).unwrap_or_default();
    format!("{ts:>18} {:03X} {} {}", f.id, f.frame, signals_text(f))
}

/// The text summary shared by `decode` and `watch`.
fn print_summary(
    d: &ControllerDef,
    label: &str,
    bus: Option<&str>,
    summary: &Summary,
    bad_lines: usize,
) {
    println!(
        "{} ({}), set {}: {} frame(s), {} decoded",
        d.id,
        d.validation.as_str(),
        label,
        summary.frames,
        summary.decoded
    );
    let unit_of = |frame: &str, sig: &str| -> String {
        d.buses
            .iter()
            .flat_map(|b| &b.frames)
            .find(|f| f.name == frame)
            .and_then(|f| f.signals.iter().find(|s| s.name == sig))
            .map(|s| s.unit.clone())
            .unwrap_or_default()
    };
    if !summary.live.is_empty() {
        println!("\nLive channels:");
        for l in &d.live {
            if let Some(s) = summary.live.get(&l.name) {
                let in_set = match (&l.source, bus) {
                    (LiveSource::CanSignal { .. }, None) => true,
                    (LiveSource::CanSignal { bus: b, .. }, Some(x)) => b.eq_ignore_ascii_case(x),
                    _ => false,
                };
                if in_set {
                    println!("  {:<26} {}", l.name, stats_text(s, &l.unit));
                }
            }
        }
    }
    if !summary.per_frame.is_empty() {
        println!("\nFrames:");
        for (name, f) in &summary.per_frame {
            let span = match (f.first_ts, f.last_ts) {
                (Some(a), Some(b)) if b > a => format!("  {:.3} s span", b - a),
                _ => String::new(),
            };
            println!("  0x{:03X} {name}  x{}{span}", f.id, f.count);
            for (sig, st) in &f.signals {
                println!("      {:<34} {}", sig, stats_text(st, &unit_of(name, sig)));
            }
        }
    } else {
        println!("  no frame of this definition's set(s) seen");
    }
    if bad_lines > 0 {
        println!("  ({bad_lines} unparsed line(s) skipped)");
    }
    if d.validation < opentune_drivetrain::ctrldef::ValidationState::RealImageTested {
        println!(
            "\nnote: {} is {} — its layouts are not yet checked against a capture from a real car.",
            d.id,
            d.validation.as_str()
        );
    }
}

/// Options of `controller watch` after the definition is resolved.
struct WatchArgs {
    driver: String,
    port: Option<String>,
    baud: Option<String>,
    bitrate: Option<u32>,
    bus: Option<String>,
    duration: Option<f64>,
    interval: f64,
    frames: bool,
    out: Option<PathBuf>,
    opts: Vec<String>,
    json: bool,
}

/// How long and how to show a watch.
struct WatchCfg {
    duration: Option<Duration>,
    /// `None`: no snapshots.
    interval: Option<Duration>,
    /// Print each decoded frame.
    frames: bool,
}

/// The latest decoded frame of each frame name, by id, as a block of lines.
fn snapshot_text(
    elapsed: Duration,
    s: &Summary,
    latest: &BTreeMap<(u32, String), DecodedFrame>,
) -> String {
    let mut out = format!(
        "--- {:.1} s: {} frame(s), {} decoded\n",
        elapsed.as_secs_f64(),
        s.frames,
        s.decoded
    );
    for ((id, name), f) in latest {
        let n = s.per_frame.get(name).map(|p| p.count).unwrap_or(0);
        out.push_str(&format!(
            "0x{id:03X} {name:<12} x{n:<7} {}\n",
            signals_text(f)
        ));
    }
    out
}

/// Receive, decode and show frames until `stop`, the duration, or a monitor
/// error. Only reads from the monitor: [`CanMonitor`] has no transmit path.
#[allow(clippy::too_many_arguments)]
fn watch_loop<L: Write>(
    mon: &mut dyn CanMonitor,
    dec: &Decoder<'_>,
    label: &str,
    accepts: &dyn Fn(u32) -> bool,
    stop: &AtomicBool,
    cfg: &WatchCfg,
    mut log: Option<&mut FrameWriter<L>>,
    out: &mut dyn Write,
) -> Result<Summary> {
    let started = Instant::now();
    let mut last_snap = Instant::now();
    let mut sum = Summarizer::new(dec, label);
    let mut latest: BTreeMap<(u32, String), DecodedFrame> = BTreeMap::new();
    let mut fresh = false;
    if let Some(w) = log.as_mut() {
        w.start()?;
    }
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        if cfg.duration.is_some_and(|d| started.elapsed() >= d) {
            break;
        }
        match mon.next_frame(100).map_err(|e| anyhow!("{e}"))? {
            Some(f) => {
                if let Some(w) = log.as_mut() {
                    w.write(&f)?;
                }
                if accepts(f.id()) {
                    let ts = f.ts_us as f64 / 1e6;
                    if let Some(d) = sum.push(RawFrame {
                        ts: Some(ts),
                        id: f.id(),
                        extended: f.extended,
                        data: f.data(),
                    }) {
                        if cfg.frames {
                            writeln!(out, "{}", frame_line(Some(ts), &d))?;
                        }
                        latest.insert((d.id, d.frame.clone()), d);
                        fresh = true;
                    }
                }
            }
            None => {
                if let Some(w) = log.as_mut() {
                    w.tick(started.elapsed().as_micros() as u64)?;
                }
            }
        }
        if let Some(iv) = cfg.interval {
            if !cfg.frames && fresh && last_snap.elapsed() >= iv {
                last_snap = Instant::now();
                fresh = false;
                write!(
                    out,
                    "{}",
                    snapshot_text(started.elapsed(), sum.summary(), &latest)
                )?;
                out.flush()?;
            }
        }
    }
    if let Some(w) = log.as_mut() {
        w.finish()?;
    }
    Ok(sum.finish())
}

fn watch(reg: &Registry, d: &ControllerDef, a: WatchArgs) -> Result<()> {
    if d.buses.is_empty() {
        bail!("{} defines no CAN frame sets to decode with", d.id);
    }
    let bus = a
        .bus
        .clone()
        .or_else(|| (d.buses.len() == 1).then(|| d.buses[0].name.clone()));
    let dec = Decoder::new(d, bus.as_deref()).map_err(|e| anyhow!(e))?;
    let label = bus.clone().unwrap_or_else(|| "all".into());
    let duration = match a.duration {
        Some(s) if s.is_finite() && s > 0.0 => Some(Duration::from_secs_f64(s)),
        Some(_) => bail!("--duration must be a positive number of seconds"),
        None => None,
    };
    if !(a.interval.is_finite() && a.interval >= 0.0) {
        bail!("--interval must be 0 or a positive number of seconds");
    }
    let cfg = WatchCfg {
        duration,
        interval: (a.interval > 0.0).then(|| Duration::from_secs_f64(a.interval)),
        frames: a.frames,
    };
    // The set's bitrate, or the common one of all sets.
    let set_bitrate = match bus.as_deref() {
        Some(b) => d.bus(b).map(|s| s.bitrate),
        None => {
            let first = d.buses[0].bitrate;
            d.buses.iter().all(|s| s.bitrate == first).then_some(first)
        }
    };
    let bitrate = a.bitrate.or(set_bitrate);
    // Without a recording, let the adapter drop ids the definition does not
    // know; with one, record everything.
    let ids = dec.ids();
    let filter = if a.out.is_some() {
        Vec::new()
    } else {
        ids.clone()
    };
    let mut opts = monitor_opts(a.port.as_deref(), a.baud.as_deref(), None, bitrate, filter);
    for kv in &a.opts {
        let (k, v) = kv
            .split_once('=')
            .ok_or_else(|| anyhow!("--opt expects KEY=VALUE, got '{kv}'"))?;
        opts.options.insert(k.trim().into(), v.trim().into());
    }
    let mut drv = reg
        .make(&a.driver)
        .ok_or_else(|| anyhow!("unknown driver '{}' (see `opentune drivers`)", a.driver))?;
    let mon = drv.can_monitor().ok_or_else(|| {
        anyhow!(
            "driver '{}' cannot capture raw CAN traffic (see `opentune candump --help`)",
            a.driver
        )
    })?;
    let file = match &a.out {
        Some(p) => {
            Some(std::fs::File::create(p).with_context(|| format!("create {}", p.display()))?)
        }
        None => None,
    };
    if let Err(e) = mon.start(&opts) {
        if let Some(p) = &a.out {
            drop(file);
            let _ = std::fs::remove_file(p);
        }
        bail!("start listening on {}: {e}", a.driver);
    }
    eprintln!(
        "watching {} with {} (set {}, {}) — listen-only: {}{}{}",
        if mon.describe().is_empty() {
            a.driver.clone()
        } else {
            mon.describe()
        },
        d.id,
        label,
        bitrate
            .map(|b| format!("{b} bit/s"))
            .unwrap_or_else(|| "adapter bitrate".into()),
        mon.listen_only().as_str(),
        a.out
            .as_ref()
            .map(|p| format!(" — recording → {}", p.display()))
            .unwrap_or_default(),
        if duration.is_none() {
            " (Ctrl-C to stop)"
        } else {
            ""
        }
    );
    let stop = Arc::new(AtomicBool::new(false));
    {
        let stop = stop.clone();
        // Best effort: if a handler is already installed, --duration still ends it.
        let _ = ctrlc::set_handler(move || stop.store(true, Ordering::Relaxed));
    }
    let mut writer = file.map(|f| {
        FrameWriter::new(
            BufWriter::new(f),
            a.out.as_deref().map(format_for_path).unwrap_or_default(),
            &mon.channel(),
            mon.wall_base_us(),
        )
    });
    let accepts = |id: u32| ids.contains(&id);
    let res = watch_loop(
        mon,
        &dec,
        &label,
        &accepts,
        &stop,
        &cfg,
        writer.as_mut(),
        &mut std::io::stdout(),
    );
    let _ = mon.stop();
    let summary = res.map_err(|e| anyhow!("watch failed: {e}"))?;
    if a.json {
        println!("{}", serde_json::to_string_pretty(&summary)?);
        return Ok(());
    }
    println!();
    print_summary(d, &label, bus.as_deref(), &summary, 0);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use opentune_core::{MonitorOpts, TimedFrame};
    use std::collections::VecDeque;

    /// A monitor that hands out scripted frames, then stays quiet.
    struct Scripted {
        frames: VecDeque<TimedFrame>,
        started: bool,
    }

    impl CanMonitor for Scripted {
        fn start(&mut self, _: &MonitorOpts) -> opentune_core::Result<()> {
            self.started = true;
            Ok(())
        }
        fn next_frame(&mut self, _: u64) -> opentune_core::Result<Option<TimedFrame>> {
            Ok(self.frames.pop_front())
        }
        fn stop(&mut self) -> opentune_core::Result<()> {
            Ok(())
        }
        fn wall_base_us(&self) -> u64 {
            1_700_000_000_000_000
        }
    }

    fn nag52() -> ControllerDef {
        let p = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../ctrldefs/ultimate-nag52-custom-can.json");
        ControllerDef::from_json(&std::fs::read_to_string(p).unwrap()).unwrap()
    }

    fn script() -> Scripted {
        // Payloads from the firmware's compiled headers (see the drivetrain
        // test ctrldef_ultimate_nag52_custom_can.rs).
        let f = |ts, id, d: [u8; 8]| TimedFrame::classic(ts, id, false, d.to_vec());
        Scripted {
            frames: VecDeque::from(vec![
                f(0, 0x100, [0x82, 0x7D, 0x08, 0x66, 0x64, 0x80, 0, 0]),
                f(1_000, 0x7E8, [0; 8]),
                f(
                    2_000,
                    0x400,
                    [0x05, 0x01, 0x07, 0x3A, 0x04, 0xB0, 0x6E, 0x40],
                ),
                f(3_000, 0x410, [0xA8, 0, 0, 0, 0, 0, 0x09, 0xB0]),
                f(23_000, 0x410, [0x00, 0, 0, 0, 0, 0, 0, 0]),
            ]),
            started: false,
        }
    }

    #[test]
    fn watch_decodes_live_frames_and_records_everything() {
        let d = nag52();
        let dec = Decoder::new(&d, None).unwrap();
        let ids = dec.ids();
        let mut mon = script();
        mon.start(&MonitorOpts::default()).unwrap();
        let stop = AtomicBool::new(false);
        let cfg = WatchCfg {
            duration: Some(Duration::from_millis(60)),
            interval: None,
            frames: true,
        };
        let mut log = Vec::new();
        let mut w = FrameWriter::new(
            &mut log,
            Default::default(),
            &mon.channel(),
            mon.wall_base_us(),
        );
        let mut out = Vec::new();
        let s = watch_loop(
            &mut mon,
            &dec,
            "customcan",
            &|id| ids.contains(&id),
            &stop,
            &cfg,
            Some(&mut w),
            &mut out,
        )
        .unwrap();
        assert!(mon.started);
        // The unknown 0x7E8 is recorded but not counted as one of ours.
        assert_eq!((s.frames, s.decoded), (4, 4));
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("100 ENGINE_100 T_COOLANT=90 degC"), "{text}");
        assert!(
            text.contains("A_GEAR=D2") && text.contains("T_OEL=60 degC"),
            "{text}"
        );
        assert!(
            text.contains("TRQ_REQ_CTRL=normal_speed") && text.contains("TRQ_REQ_TRQ=120 Nm"),
            "{text}"
        );
        assert!(text.contains("TRQ_REQ_TRQ=n/a"), "{text}");
        let rec = String::from_utf8(log).unwrap();
        for id in ["100#827D086664800000", "7E8#", "410#A8000000000009B0"] {
            assert!(rec.contains(id), "{id} not recorded:\n{rec}");
        }
    }

    #[test]
    fn watch_snapshots_show_the_latest_value_per_frame() {
        let d = nag52();
        let dec = Decoder::new(&d, None).unwrap();
        let ids = dec.ids();
        let mut mon = script();
        let stop = AtomicBool::new(false);
        let cfg = WatchCfg {
            duration: Some(Duration::from_millis(60)),
            interval: Some(Duration::from_millis(1)),
            frames: false,
        };
        let mut out = Vec::new();
        let s = watch_loop::<Vec<u8>>(
            &mut mon,
            &dec,
            "customcan",
            &|id| ids.contains(&id),
            &stop,
            &cfg,
            None,
            &mut out,
        )
        .unwrap();
        assert_eq!(s.per_frame["UN52_410"].count, 2);
        let text = String::from_utf8(out).unwrap();
        let last = text.rsplit("--- ").next().unwrap();
        // The last snapshot holds the newest 0x410 (no request) and the
        // older frames' latest values, ordered by id.
        assert!(last.contains("4 frame(s), 4 decoded"), "{text}");
        let p100 = last.find("0x100 ENGINE_100").expect("0x100");
        let p400 = last.find("0x400 UN52_400").expect("0x400");
        let p410 = last.find("0x410 UN52_410").expect("0x410");
        assert!(p100 < p400 && p400 < p410, "{last}");
        assert!(last.contains("TRQ_REQ_CTRL=none"), "{last}");
    }

    #[test]
    fn watch_stops_on_the_stop_flag() {
        let d = nag52();
        let dec = Decoder::new(&d, None).unwrap();
        let mut mon = script();
        let stop = AtomicBool::new(true);
        let cfg = WatchCfg {
            duration: None,
            interval: None,
            frames: false,
        };
        let s = watch_loop::<Vec<u8>>(
            &mut mon,
            &dec,
            "customcan",
            &|_| true,
            &stop,
            &cfg,
            None,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(s.frames, 0);
    }
}
