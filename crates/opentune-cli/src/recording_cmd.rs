//! `--record FILE` and `opentune recording info|sanitize`.
use crate::context::CliContext;
use anyhow::{anyhow, bail, Result};
use opentune_driver_replay::recorder::{Recorder, Slot};
use opentune_driver_replay::{sanitize, Info, Recording, PRIVACY_NOTE};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(clap::Subcommand)]
pub enum RecordingAction {
    /// What a recording holds: runs, modules, how many requests and errors,
    /// gaps and damaged lines. Prints no answers.
    Info {
        /// The recording.
        file: PathBuf,
        /// JSON output.
        #[arg(long)]
        json: bool,
    },
    /// Write a copy with the VIN and the known serial numbers replaced. It
    /// lists every change; check the result before you share it.
    Sanitize {
        /// The recording. It is not changed.
        file: PathBuf,
        /// The copy to write; must not exist yet.
        out: PathBuf,
    },
}

/// A recording that runs until this is dropped.
pub(crate) struct Running {
    slot: Slot,
}

impl Running {
    pub fn start(path: &Path, app: &str, ctx: &mut CliContext) -> Result<Self> {
        let app = format!("{app} {}", env!("CARGO_PKG_VERSION"));
        let rec = Recorder::start(path, &app, Some(Box::new(|m| eprintln!("{m}"))))
            .map_err(|e| anyhow!("--record {}: {e}", path.display()))?;
        let slot = Slot::new();
        slot.set(rec);
        ctx.attach_recorder(&slot);
        eprintln!("Recording to {}. {PRIVACY_NOTE}", path.display());
        Ok(Self { slot })
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let Some(s) = self.slot.take().map(|r| r.finish()) else {
            return;
        };
        // An error was reported when it happened.
        if s.error.is_none() {
            eprintln!(
                "Recorded {} request(s) and {} CAN frame(s) to {}",
                s.exchanges,
                s.frames,
                s.path.display()
            );
        }
        if s.dropped > 0 {
            eprintln!("{} record(s) are missing: the disk was too slow", s.dropped);
        }
    }
}

/// Says at the end what a replayed recording could not answer: many commands
/// show a request that fails as a module that is not there.
pub(crate) struct ReportMissing;

impl Drop for ReportMissing {
    fn drop(&mut self) {
        const SHOWN: usize = 10;
        let missing = opentune_driver_replay::take_not_recorded();
        if missing.is_empty() {
            return;
        }
        eprintln!(
            "Not in this recording, so nothing can be said about it ({}):",
            missing.len()
        );
        for m in missing.iter().take(SHOWN) {
            eprintln!("  {m}");
        }
        if missing.len() > SHOWN {
            eprintln!("  and {} more", missing.len() - SHOWN);
        }
    }
}

pub fn run(action: RecordingAction) -> Result<()> {
    let load = |p: &Path| Recording::load(p).map_err(|e| anyhow!(e));
    match action {
        RecordingAction::Info { file, json } => {
            let info = Info::of(&load(&file)?);
            if json {
                println!("{}", serde_json::to_string_pretty(&info)?);
            } else {
                print!("{info}");
            }
        }
        RecordingAction::Sanitize { file, out } => {
            let (clean, report) = sanitize(&load(&file)?);
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true).create_new(true);
            // Private until the user has checked it.
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let mut f = match opts.open(&out) {
                Ok(f) => f,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    bail!("{} exists already; choose another name", out.display())
                }
                Err(e) => bail!("{}: {e}", out.display()),
            };
            f.write_all(clean.to_text().as_bytes())?;
            f.sync_all()?;
            for c in &report.changes {
                println!("{}: {} -> {} ({}x)", c.what, c.was, c.now, c.records);
            }
            for r in &report.removed {
                println!("Taken out: {r}");
            }
            for c in &report.check {
                println!("Check this yourself: {c}");
            }
            if report.changes.is_empty() {
                println!("No VIN or known serial number was found.");
            }
            println!("Wrote {}", out.display());
            println!("{}", sanitize::WARNING);
        }
    }
    Ok(())
}
