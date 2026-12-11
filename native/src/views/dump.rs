//! One-click dump: read an ECU's memory N times, verify the reads are
//! byte-identical, archive the verified image into the backup vault with the
//! ECU id, and show a clear completed state (bytes, SHA-256, CRC-32, vault
//! path) or the failure. This is the native guided flow for the CLI's
//! `opentune dump`.
//!
//! ## Read-only, by construction
//!
//! The read runs over [`AdapterAccess::read_image`](crate::host::AdapterAccess::read_image),
//! which delegates to the driver's own `read_memory` (the UDS upload path, a
//! loader, or the mock driver's file read). Nothing is ever written: the view
//! sends no mutate / actuate and needs no confirmation. Archiving creates a
//! NEW file in the vault (the vault never overwrites), so there is nothing to
//! back up first.
//!
//! ## Honesty about which ECUs can be read
//!
//! A full read only works where the adapter/ECU supports it: the `mock`
//! driver (offline, file-backed), a bench / boot-capable ECU, or a loader.
//! EDC16 / EDC17 over OBD refuse a full read (UDS requestUpload 0x35 is
//! refused), and the virtual car has no flash memory. In every such case the
//! driver's own error is surfaced to the user unchanged (`Outcome::Failed`);
//! the flow never fabricates a read.
//!
//! ## Verify
//!
//! The first read is the reference. Each further read is compared to it byte
//! for byte; the first mismatch fails the whole run and archives nothing (a
//! read that does not reproduce is not trustworthy). Only once all N reads
//! agree is the image archived. `N = 1` (the default) archives the single
//! read, as the CLI's `dump` does.

use crate::host::{AdapterAccess, DiagTarget, Host, JobHandle, NativeView, Tier, ViewGroup};
use crate::icons;
use crate::theme::{self, Tone};
use eframe::egui::{self, RichText};
use opentune_core::{EcuId, MemoryRegion};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Registration tier: a full image read is a safe, read-only operation, so
/// the view ships in every build (like the CLI's un-gated `dump`).
pub const TIER: Tier = Tier::Public;

pub fn create() -> Box<dyn NativeView> {
    Box::new(DumpView::default())
}

/// The highest read count the stepper offers.
const MAX_READS: u32 = 16;

/// What one read of the ECU returns through the adapter.
type Read = (EcuId, Vec<u8>);

/// A dump run in progress: N reads of `region` on `target`, compared to the
/// first.
struct Run {
    region: MemoryRegion,
    target: DiagTarget,
    total: u32,
    /// Reads completed so far.
    done: u32,
    /// The reference read (identity + bytes) every later read must match.
    first: Option<Read>,
    job: JobHandle<Read>,
    /// Where the verified image is archived.
    vault_dir: PathBuf,
}

/// The end state shown when a run finishes.
enum Outcome {
    Done {
        reads: u32,
        bytes: usize,
        sha: String,
        crc: u32,
        ecu: String,
        region: MemoryRegion,
        path: PathBuf,
    },
    Failed(String),
}

pub struct DumpView {
    addr: String,
    len: String,
    count: u32,
    /// The chosen vault folder; `None` falls back to the opened dump's vault.
    folder: Option<PathBuf>,
    run: Option<Run>,
    outcome: Option<Outcome>,
    msg: Option<(Tone, String)>,
}

impl Default for DumpView {
    fn default() -> Self {
        Self {
            addr: "0x0".into(),
            len: String::new(),
            count: 1,
            folder: None,
            run: None,
            outcome: None,
            msg: None,
        }
    }
}

/// Parse a length: `0x…` / `…h` hex, else decimal (then hex as a fallback).
fn parse_len(s: &str) -> Option<u32> {
    let t = s.trim();
    if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        u32::from_str_radix(h, 16).ok()
    } else if let Some(h) = t.strip_suffix('h').or_else(|| t.strip_suffix('H')) {
        u32::from_str_radix(h, 16).ok()
    } else {
        t.parse::<u32>()
            .ok()
            .or_else(|| u32::from_str_radix(t, 16).ok())
    }
}

/// Spawn one read of `region` on `target` (read `k` of `n`), reporting
/// per-byte progress to the job sink.
fn spawn_read(
    host: &Host<'_>,
    a: Arc<dyn AdapterAccess>,
    target: DiagTarget,
    region: MemoryRegion,
    k: u32,
    n: u32,
) -> JobHandle<Read> {
    host.spawn_job("dump read", move |sink| {
        let s = sink.clone();
        a.read_image("dump", target, region, move |pr| {
            let frac = if pr.total > 0 {
                pr.done as f32 / pr.total as f32
            } else {
                0.0
            };
            s.set(
                frac,
                format!("read {k} of {n} · {} / {} bytes", pr.done, pr.total),
            );
        })
    })
}

/// Archive the verified image, labelled with the ECU id (as the CLI `dump`).
fn archive(dir: &Path, ecu: &EcuId, region: MemoryRegion, data: &[u8]) -> Result<PathBuf, String> {
    opentune_flashing::flash::vault::save_backup(dir, ecu, region, data).map_err(|e| format!("{e}"))
}

/// A short, human label for the ECU an archive was taken from.
fn ecu_label(ecu: &EcuId) -> String {
    ecu.ecu_name
        .clone()
        .or_else(|| ecu.sw_number.clone())
        .or_else(|| ecu.vin.clone())
        .unwrap_or_else(|| "unknown ECU".into())
}

impl DumpView {
    fn busy(&self) -> bool {
        self.run.is_some()
    }

    /// Start a dump: parse the region, resolve the target and vault, then
    /// spawn the first read.
    fn start(&mut self, host: &Host<'_>) {
        self.outcome = None;
        self.msg = None;
        let Some(addr) = crate::hex::parse_addr(&self.addr) else {
            self.msg = Some((Tone::Crit, "address is not a valid hex number".into()));
            return;
        };
        let Some(len) = parse_len(&self.len).filter(|&l| l > 0) else {
            self.msg = Some((
                Tone::Crit,
                "length must be a positive number of bytes".into(),
            ));
            return;
        };
        let total = self.count.clamp(1, MAX_READS);
        let target = match host.target() {
            Ok(t) => t,
            Err(e) => {
                self.msg = Some((Tone::Crit, e));
                return;
            }
        };
        let Some(a) = host.adapter() else {
            self.msg = Some((Tone::Crit, "connect an adapter first (top bar)".into()));
            return;
        };
        let Some(vault_dir) = self
            .folder
            .clone()
            .or_else(|| host.image_path().map(crate::views::vault::vault_dir_for))
        else {
            self.msg = Some((
                Tone::Crit,
                "choose a vault folder first (or open a dump so its folder's vault is used)".into(),
            ));
            return;
        };
        let region = MemoryRegion::new(addr as u32, len);
        let job = spawn_read(host, a, target, region, 1, total);
        self.run = Some(Run {
            region,
            target,
            total,
            done: 0,
            first: None,
            job,
            vault_dir,
        });
    }

    /// Advance the run: collect a finished read, verify it, and either spawn
    /// the next read or archive the verified image.
    fn tick(&mut self, host: &mut Host<'_>) {
        let Some(mut run) = self.run.take() else {
            return;
        };
        let read = match run.job.take() {
            None => {
                // still reading
                self.run = Some(run);
                return;
            }
            Some(r) => r,
        };
        match read {
            // The driver's own error (an ECU refusing 0x35, the virtual car
            // with no flash, a lost link) — surfaced, never faked.
            Err(e) => {
                self.msg = Some((Tone::Crit, "read failed".into()));
                self.outcome = Some(Outcome::Failed(e));
            }
            Ok((ecu, data)) => {
                run.done += 1;
                // The first read is the reference; every later read must
                // reproduce it byte for byte.
                let matches = run.first.as_ref().map(|(_, reference)| data == *reference);
                match matches {
                    // Reproduces the reference: this copy is discarded.
                    Some(true) => {}
                    Some(false) => {
                        let ref_len = run.first.as_ref().map_or(0, |(_, r)| r.len());
                        let msg = format!(
                            "read {} of {} does not match read 1 — the bytes differ \
                             (reference {} B, this read {} B). A read that does not reproduce is \
                             not trustworthy; nothing was archived. Check the connection and the \
                             ECU, then try again.",
                            run.done,
                            run.total,
                            ref_len,
                            data.len()
                        );
                        self.msg = Some((Tone::Crit, "reads disagree — not archived".into()));
                        self.outcome = Some(Outcome::Failed(msg));
                        return;
                    }
                    // The first read: keep it as the reference.
                    None => run.first = Some((ecu, data)),
                }
                if run.done < run.total {
                    match host.adapter() {
                        Some(a) => {
                            run.job = spawn_read(
                                host,
                                a,
                                run.target,
                                run.region,
                                run.done + 1,
                                run.total,
                            );
                            self.run = Some(run);
                        }
                        None => {
                            self.outcome = Some(Outcome::Failed("the adapter disconnected".into()));
                        }
                    }
                } else {
                    self.finish(host, run);
                }
            }
        }
    }

    /// Archive the verified image and record the completed state.
    fn finish(&mut self, host: &mut Host<'_>, run: Run) {
        let (ecu, data) = run.first.expect("a reference read");
        match archive(&run.vault_dir, &ecu, run.region, &data) {
            Ok(path) => {
                let sha = sha256_hex(&data);
                let crc = crate::views::vault::crc32(&data);
                host.status(format!(
                    "Dump complete: {} bytes archived to {}",
                    data.len(),
                    path.display()
                ));
                self.msg = Some((
                    Tone::Ok,
                    format!("{} reads verified identical — archived", run.total),
                ));
                self.outcome = Some(Outcome::Done {
                    reads: run.total,
                    bytes: data.len(),
                    sha,
                    crc,
                    ecu: ecu_label(&ecu),
                    region: run.region,
                    path,
                });
            }
            Err(e) => {
                self.msg = Some((Tone::Crit, "archiving failed".into()));
                self.outcome = Some(Outcome::Failed(format!(
                    "all {} reads matched, but archiving the image failed: {e}",
                    run.total
                )));
            }
        }
    }

    fn form(&mut self, ui: &mut egui::Ui, t: &theme::Tokens, host: &mut Host<'_>) {
        theme::section_label(ui, t, "Region");
        ui.horizontal(|ui| {
            ui.label(RichText::new("Address").color(t.fg_dim));
            ui.add(egui::TextEdit::singleline(&mut self.addr).desired_width(130.0));
            ui.label(RichText::new("Length").color(t.fg_dim));
            ui.add(egui::TextEdit::singleline(&mut self.len).desired_width(130.0));
        });
        if let Some(img) = host.image() {
            let n = img.len();
            if theme::button(ui, t, Some(icons::HARD_DRIVE), "From opened dump")
                .on_hover_text("Fill the region from the dump open in the Flash view")
                .clicked()
            {
                self.addr = "0x0".into();
                self.len = format!("0x{n:X}");
            }
        }

        ui.add_space(8.0);
        theme::section_label(ui, t, "Reads to verify");
        ui.horizontal(|ui| {
            if theme::button(ui, t, None, "−").clicked() && self.count > 1 {
                self.count -= 1;
            }
            ui.label(RichText::new(self.count.to_string()).strong().size(15.0));
            if theme::button(ui, t, None, "+").clicked() && self.count < MAX_READS {
                self.count += 1;
            }
            ui.label(
                RichText::new(if self.count == 1 {
                    "a single read (as the CLI `dump`)".to_string()
                } else {
                    format!("read {} times and require every read to match", self.count)
                })
                .color(t.fg_faint),
            );
        });

        ui.add_space(8.0);
        theme::section_label(ui, t, "Vault");
        ui.horizontal_wrapped(|ui| {
            if theme::button(ui, t, Some(icons::FLOPPY_DISK), "Choose vault folder…").clicked() {
                if let Some(d) = host.pick_dir("Vault folder for the dump") {
                    self.folder = Some(d);
                }
            }
            let where_to = match &self.folder {
                Some(d) => d.display().to_string(),
                None => match host.image_path() {
                    Some(p) => format!(
                        "{} (beside the opened dump)",
                        crate::views::vault::vault_dir_for(p).display()
                    ),
                    None => "— choose a folder, or open a dump first".into(),
                },
            };
            ui.label(RichText::new(where_to).color(t.fg_dim).monospace());
        });
    }

    fn progress_ui(&mut self, ui: &mut egui::Ui, t: &theme::Tokens) {
        let Some(run) = &self.run else {
            return;
        };
        let (frac, line) = run.job.progress();
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            theme::pill(
                ui,
                t,
                &format!("reading {} of {}", run.done + 1, run.total),
                Tone::Accent,
                false,
            );
            if run.done > 0 {
                theme::pill(ui, t, &format!("{} verified", run.done), Tone::Ok, false);
            }
        });
        ui.add_space(4.0);
        ui.add(egui::ProgressBar::new(frac).text(if line.is_empty() {
            "reading…".into()
        } else {
            line
        }));
    }

    fn outcome_ui(&mut self, ui: &mut egui::Ui, t: &theme::Tokens) {
        let Some(outcome) = &self.outcome else {
            return;
        };
        ui.add_space(10.0);
        theme::hline(ui, t.border);
        ui.add_space(10.0);
        match outcome {
            Outcome::Done {
                reads,
                bytes,
                sha,
                crc,
                ecu,
                region,
                path,
            } => {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icons::SEAL_CHECK).size(22.0).color(t.ok));
                    ui.label(
                        RichText::new("Dump complete")
                            .strong()
                            .size(16.0)
                            .color(t.fg),
                    );
                    theme::pill(
                        ui,
                        t,
                        &if *reads == 1 {
                            "1 read".to_string()
                        } else {
                            format!("{reads} reads identical")
                        },
                        Tone::Ok,
                        false,
                    );
                });
                ui.add_space(6.0);
                let row = |ui: &mut egui::Ui, k: &str, v: String| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(k).color(t.fg_dim));
                        ui.label(RichText::new(v).color(t.fg).monospace());
                    });
                };
                row(ui, "ECU", ecu.clone());
                row(
                    ui,
                    "Region",
                    format!("0x{:08X} · {} bytes", region.address, region.length),
                );
                row(ui, "Bytes", bytes.to_string());
                row(ui, "SHA-256", sha.clone());
                row(ui, "CRC-32", format!("0x{crc:08X}"));
                row(ui, "Vault", path.display().to_string());
            }
            Outcome::Failed(e) => {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icons::WARNING).size(22.0).color(t.crit));
                    ui.label(RichText::new("Dump failed").strong().size(16.0).color(t.fg));
                });
                ui.add_space(6.0);
                ui.label(RichText::new(e).color(t.fg_dim));
            }
        }
        ui.add_space(8.0);
        if theme::button(ui, t, Some(icons::ARROW_COUNTER_CLOCKWISE), "New dump").clicked() {
            self.outcome = None;
            self.msg = None;
        }
    }
}

impl NativeView for DumpView {
    fn id(&self) -> &str {
        "dump"
    }
    fn label(&self) -> &str {
        "Dump"
    }
    fn icon(&self) -> &str {
        icons::HARD_DRIVE
    }
    fn group(&self) -> ViewGroup {
        ViewGroup::Calibration
    }
    fn tier(&self) -> Tier {
        TIER
    }

    fn ui(&mut self, ui: &mut egui::Ui, host: &mut Host<'_>) {
        self.tick(host);
        let t = *host.tokens();
        if self.busy() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(120));
        }
        theme::panel(
            ui,
            &t,
            "Dump",
            |_| {},
            |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(
                            "Read an ECU's memory, verify the reads agree, and archive the \
                             verified image to the backup vault. Read-only.",
                        )
                        .color(t.fg_dim),
                    );
                    ui.label(
                        RichText::new(
                            "A full read works only where the adapter/ECU supports it (the mock \
                             driver, a loader, a boot-capable ECU). EDC16/EDC17 over OBD refuse a \
                             full read — the driver's error is shown, not hidden.",
                        )
                        .color(t.fg_faint)
                        .italics(),
                    );
                    ui.add_space(10.0);

                    self.form(ui, &t, host);

                    ui.add_space(12.0);
                    let can_start =
                        !self.busy() && host.adapter().is_some() && host.target().is_ok();
                    let start = ui
                        .add_enabled_ui(can_start, |ui| {
                            theme::primary_button(ui, &t, Some(icons::DOWNLOAD), "Start dump")
                        })
                        .inner
                        .on_disabled_hover_text(
                            "Connect an adapter (top bar) with a usable target module first.",
                        );
                    if start.clicked() {
                        self.start(host);
                    }

                    if let Some((tone, m)) = &self.msg {
                        ui.add_space(8.0);
                        theme::pill(ui, &t, m, *tone, false);
                    }

                    self.progress_ui(ui, &t);
                    self.outcome_ui(ui, &t);
                });
            },
        );
    }
}

// ---------------------------------------------------------------------------
// SHA-256 (self-contained; no extra dependency)
// ---------------------------------------------------------------------------

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

/// SHA-256 digest of `data`.
fn sha256(data: &[u8]) -> [u8; 32] {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bitlen = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bitlen.to_be_bytes());

    for block in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (word, bytes) in w.iter_mut().zip(block.as_chunks::<4>().0) {
            *word = u32::from_be_bytes(*bytes);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for (ki, wi) in SHA256_K.iter().zip(w.iter()) {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(*ki)
                .wrapping_add(*wi);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (hv, v) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *hv = hv.wrapping_add(v);
        }
    }
    let mut out = [0u8; 32];
    for (chunk, hv) in out.as_chunks_mut::<4>().0.iter_mut().zip(h.iter()) {
        *chunk = hv.to_be_bytes();
    }
    out
}

fn sha256_hex(data: &[u8]) -> String {
    let mut s = String::with_capacity(64);
    for b in sha256(data) {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::super::coding::simkit::Fixture;
    use super::*;
    use crate::host::{Ack, BackupReceipt, DiagJob, LinkInfo};
    use opentune_core::{Phase, Progress};
    use std::any::Any;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    /// An adapter that serves an in-memory image through `read_image`, counts
    /// reads, and can corrupt one chosen read or fail every read (a driver
    /// refusing a full read).
    struct ReadAdapter {
        image: Vec<u8>,
        reads: Mutex<u32>,
        /// The 1-based read whose bytes are flipped (a non-reproducing read).
        corrupt_on: Option<u32>,
        /// Every read fails with this error (e.g. an EDC17 refusing 0x35).
        fail: Option<String>,
    }

    impl ReadAdapter {
        fn new(image: Vec<u8>) -> Self {
            Self {
                image,
                reads: Mutex::new(0),
                corrupt_on: None,
                fail: None,
            }
        }
        fn reads(&self) -> u32 {
            *self.reads.lock().unwrap()
        }
    }

    impl AdapterAccess for ReadAdapter {
        fn link(&self) -> LinkInfo {
            LinkInfo {
                driver: "mock".into(),
                port: "mem".into(),
                connected: true,
                battery_v: Some(12.6),
                target: None,
            }
        }
        fn read_job(
            &self,
            _op: &str,
            _t: DiagTarget,
            _job: DiagJob,
        ) -> Result<Box<dyn Any + Send>, String> {
            Err("this test adapter only serves read_image".into())
        }
        fn mutate_job(
            &self,
            _op: &str,
            _ack: Ack,
            _b: &BackupReceipt,
            _job: DiagJob,
        ) -> Result<Box<dyn Any + Send>, String> {
            Err("this test adapter is read-only".into())
        }
        fn read_image_job(
            &self,
            _op: &str,
            _target: DiagTarget,
            region: MemoryRegion,
            mut progress: crate::host::ImageProgress,
        ) -> Result<Read, String> {
            if let Some(e) = &self.fail {
                return Err(e.clone());
            }
            let k = {
                let mut n = self.reads.lock().unwrap();
                *n += 1;
                *n
            };
            progress(Progress {
                phase: Phase::Read,
                done: 0,
                total: region.length as u64,
            });
            let start = region.address as usize;
            let end = start
                .checked_add(region.length as usize)
                .filter(|&e| e <= self.image.len())
                .ok_or("read past end of image")?;
            let mut data = self.image[start..end].to_vec();
            if self.corrupt_on == Some(k) {
                if let Some(b) = data.first_mut() {
                    *b ^= 0xFF;
                }
            }
            progress(Progress {
                phase: Phase::Read,
                done: region.length as u64,
                total: region.length as u64,
            });
            let ecu = EcuId {
                ecu_name: Some("mock-ecu".into()),
                sw_number: Some("1037SW".into()),
                ..Default::default()
            };
            Ok((ecu, data))
        }
    }

    fn drive(v: &mut DumpView, fx: &mut Fixture) {
        let t0 = Instant::now();
        while v.run.is_some() {
            fx.host(DiagTarget::ENGINE, |h| v.tick(h));
            assert!(t0.elapsed() < Duration::from_secs(10), "dump run stuck");
            std::thread::sleep(Duration::from_millis(3));
        }
    }

    fn view(count: u32, dir: &Path) -> DumpView {
        DumpView {
            addr: "0x0".into(),
            len: "0x40".into(),
            count,
            folder: Some(dir.to_path_buf()),
            ..Default::default()
        }
    }

    fn vault_bins(dir: &Path) -> Vec<PathBuf> {
        std::fs::read_dir(dir)
            .map(|rd| {
                rd.filter_map(|e| e.ok().map(|e| e.path()))
                    .filter(|p| p.extension().is_some_and(|x| x == "bin"))
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn sha256_known_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn a_single_read_archives_to_the_vault() {
        let image: Vec<u8> = (0u16..256).map(|i| i as u8).collect();
        let adapter = Arc::new(ReadAdapter::new(image.clone()));
        let mut fx = Fixture::new("dump-single");
        fx.adapter = Some(adapter.clone());
        let mut v = view(1, &fx.dir);
        fx.host(DiagTarget::ENGINE, |h| v.start(h));
        drive(&mut v, &mut fx);
        assert_eq!(adapter.reads(), 1);
        let Some(Outcome::Done { bytes, sha, .. }) = &v.outcome else {
            panic!("expected a completed dump, got {:?}", v.msg);
        };
        assert_eq!(*bytes, 0x40);
        assert_eq!(*sha, sha256_hex(&image[..0x40]));
        assert_eq!(vault_bins(&fx.dir).len(), 1, "image archived");
        // The archived bytes are exactly the read region.
        let bin = &vault_bins(&fx.dir)[0];
        assert_eq!(std::fs::read(bin).unwrap(), image[..0x40]);
    }

    #[test]
    fn n_identical_reads_verify_and_archive_once() {
        let image: Vec<u8> = (0u16..256).map(|i| (i as u8) ^ 0x3C).collect();
        let adapter = Arc::new(ReadAdapter::new(image.clone()));
        let mut fx = Fixture::new("dump-nmatch");
        fx.adapter = Some(adapter.clone());
        let mut v = view(4, &fx.dir);
        fx.host(DiagTarget::ENGINE, |h| v.start(h));
        drive(&mut v, &mut fx);
        assert_eq!(adapter.reads(), 4, "all four reads ran");
        let Some(Outcome::Done { reads, .. }) = &v.outcome else {
            panic!("expected a completed dump, got {:?}", v.msg);
        };
        assert_eq!(*reads, 4);
        assert_eq!(vault_bins(&fx.dir).len(), 1, "one archive for the run");
    }

    #[test]
    fn a_differing_read_is_flagged_and_nothing_is_archived() {
        let image: Vec<u8> = (0u16..256).map(|i| i as u8).collect();
        let mut adapter = ReadAdapter::new(image);
        adapter.corrupt_on = Some(2); // the second read does not reproduce
        let adapter = Arc::new(adapter);
        let mut fx = Fixture::new("dump-mismatch");
        fx.adapter = Some(adapter.clone());
        let mut v = view(3, &fx.dir);
        fx.host(DiagTarget::ENGINE, |h| v.start(h));
        drive(&mut v, &mut fx);
        let Some(Outcome::Failed(e)) = &v.outcome else {
            panic!("expected a failure, got {:?}", v.outcome.is_some());
        };
        assert!(e.contains("does not match read 1"), "{e}");
        assert!(e.contains("not trustworthy"), "{e}");
        // The run stops at the mismatch: the third read never happens.
        assert_eq!(adapter.reads(), 2);
        assert!(vault_bins(&fx.dir).is_empty(), "mismatch archives nothing");
    }

    #[test]
    fn a_driver_that_refuses_a_full_read_surfaces_its_error() {
        let mut adapter = ReadAdapter::new(vec![0u8; 256]);
        adapter.fail = Some(
            "requestUpload (0x35) refused by the ECU: serviceNotSupported (this EDC17 has no \
             full read over OBD)"
                .into(),
        );
        let adapter = Arc::new(adapter);
        let mut fx = Fixture::new("dump-refused");
        fx.adapter = Some(adapter.clone());
        let mut v = view(1, &fx.dir);
        fx.host(DiagTarget::ENGINE, |h| v.start(h));
        drive(&mut v, &mut fx);
        let Some(Outcome::Failed(e)) = &v.outcome else {
            panic!("expected the driver error to surface");
        };
        assert!(e.contains("requestUpload (0x35) refused"), "{e}");
        assert!(vault_bins(&fx.dir).is_empty());
    }

    #[test]
    fn a_bad_region_is_refused_before_any_read() {
        let adapter = Arc::new(ReadAdapter::new(vec![0u8; 16]));
        let mut fx = Fixture::new("dump-badregion");
        fx.adapter = Some(adapter.clone());
        let mut v = view(1, &fx.dir);
        v.len = "nonsense".into();
        fx.host(DiagTarget::ENGINE, |h| v.start(h));
        assert!(v.run.is_none(), "nothing started");
        assert_eq!(adapter.reads(), 0);
        assert!(v.msg.as_ref().unwrap().1.contains("length"));
    }
}
