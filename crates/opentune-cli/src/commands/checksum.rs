//! `checksum`: verify, fix, list and attest.
//!
//! Algorithm ids resolve through the [`CliContext`]: the embedder's resolvers
//! first, then the public set. `algos` lists only the public set.
use crate::cli::ChecksumAction;
use crate::context::CliContext;
use anyhow::{anyhow, Context, Result};

/// `checksum fix --reference`: reference correction is verify-only. Judge
/// `img` against the stock `reference`, print every block, and write nothing.
/// Succeeds only when every block verifies; otherwise the error says that the
/// image was not modified and why a reference never corrects.
fn verify_against_reference(
    algo: &dyn opentune_checksum::ChecksumAlgo,
    algo_id: &str,
    img: &[u8],
    reference: &[u8],
) -> Result<()> {
    use opentune_attest::Basis;
    let ra = opentune_attest::attest_image_with_reference(algo, algo_id, img, reference).map_err(
        |e| {
            anyhow!(
                "{e}. The file was NOT modified: {}",
                opentune_checksum::REFERENCE_VERIFY_ONLY
            )
        },
    )?;
    for b in &ra.blocks {
        let verdict = match (b.ok, b.basis) {
            (true, _) => "OK  ",
            (false, Basis::Unverifiable) => "UNVERIFIABLE",
            (false, _) => "BAD ",
        };
        let basis = match b.basis {
            Basis::Algorithm => "algorithm",
            Basis::ReferenceConstant => "reference constant",
            Basis::UnchangedFromReference => "unchanged from reference",
            Basis::Unverifiable => "unknown rule, changed",
        };
        println!("{:<16} {verdict} [{basis}]", b.name);
    }
    println!("{}", ra.attestation.note);
    if ra.attestation.satisfied {
        println!(
            "Verified against the reference; nothing written ({}).",
            opentune_checksum::REFERENCE_VERIFY_ONLY
        );
        Ok(())
    } else {
        Err(anyhow!(
            "the image does not verify against the reference and was NOT modified: {}",
            opentune_checksum::REFERENCE_VERIFY_ONLY
        ))
    }
}

/// `checksum <action>`
pub fn run(ctx: &CliContext, action: ChecksumAction) -> Result<()> {
    match action {
        ChecksumAction::Verify { algo, file } => {
            use opentune_checksum::{ChecksumKind, Recognition, Representation};
            let algo = ctx.require_checksum(&algo)?;
            let img = std::fs::read(&file)?;
            // A file handed to `checksum verify` is a full ECU image; declare
            // it so, and let the algorithm narrow it (or confirm recognition).
            let reports =
                opentune_checksum::report_detailed(&*algo, &img, Representation::RawFullImage)?;
            for r in &reports {
                let rep = match r.representation {
                    Representation::RawFullImage => "full image",
                    Representation::ProgrammingBlock => "extracted block",
                    Representation::ContainerSegment => "container segment",
                    Representation::Unknown => "unknown representation",
                };
                let kind = match r.checksum_kind {
                    ChecksumKind::Embedded => "embedded",
                    ChecksumKind::Transfer => "transfer",
                };
                // A merely-consistent match must never read as a recognised
                // ECU family: only a Recognised block is "supported".
                let recog = match r.recognition {
                    Recognition::Recognised => "recognised",
                    Recognition::Consistent => "consistent-only",
                };
                println!(
                    "{:<16} {} stored=0x{:08X} computed=0x{:08X}  [{} | {} | {}]",
                    r.status.name,
                    if r.status.ok { "OK  " } else { "BAD " },
                    r.status.stored,
                    r.status.computed,
                    rep,
                    kind,
                    recog,
                );
                if r.status.ok && !r.is_supported() {
                    println!(
                        "                 note: mathematical match only — NOT a recognised {} family (do not treat as supported)",
                        algo.id()
                    );
                }
            }
        }
        ChecksumAction::Fix {
            algo,
            file,
            reference,
            only_bad,
        } => {
            let algo_id = algo;
            let algo = ctx.require_checksum(&algo_id)?;
            let mut img = std::fs::read(&file)?;
            if let Some(r) = reference {
                // Verify-only: the file is never written on this path.
                let refimg =
                    std::fs::read(&r).with_context(|| format!("read reference {}", r.display()))?;
                return verify_against_reference(&*algo, &algo_id, &img, &refimg);
            }
            let fixes = if only_bad {
                opentune_checksum::correct_bad_only(&*algo, &mut img)?
            } else {
                algo.correct(&mut img)?
            };
            // Blocks the algorithm cannot compute are skipped, not fixed: name
            // them, or the output reads as "this file is ready".
            let open = opentune_checksum::unverified(&*algo, &img)?;
            if fixes.is_empty() {
                if open.is_empty() {
                    println!("No corrections needed.");
                } else {
                    println!("Nothing was corrected.");
                }
            } else {
                std::fs::write(&file, &img)?;
                for f in fixes {
                    println!(
                        "fixed {:<16} @0x{:08X} 0x{:08X} -> 0x{:08X}",
                        f.name, f.offset, f.old, f.new
                    );
                }
            }
            for name in &open {
                println!("NOT VERIFIED {name}: rule unknown or block not found, left as it was");
            }
            if !open.is_empty() {
                println!(
                    "{} block(s) are not verified. Do not flash this file on this result alone.",
                    open.len()
                );
            }
        }
        ChecksumAction::Algos => {
            for a in opentune_checksum::algorithms() {
                println!(
                    "{:<12} {:<12} {:<4} {}",
                    a.id,
                    a.family,
                    if a.needs_reference { "ref" } else { "-" },
                    a.name
                );
                if !a.notes.is_empty() {
                    println!("               {}", a.notes);
                }
            }
        }
        ChecksumAction::Attest {
            algo,
            file,
            out,
            reference,
        } => {
            let img = std::fs::read(&file).map_err(|e| anyhow!("read {}: {e}", file.display()))?;
            // A `file:` descriptor reports why it failed to load.
            let imp = if algo.starts_with("file:") {
                ctx.require_checksum(&algo)?
            } else {
                ctx.checksum(&algo).ok_or_else(|| {
                    anyhow!(
                        "{}",
                        opentune_attest::AttestError::UnknownAlgorithm(algo.clone())
                    )
                })?
            };
            let att = match reference {
                Some(r) => {
                    let refimg = std::fs::read(&r)
                        .map_err(|e| anyhow!("read reference {}: {e}", r.display()))?;
                    let ra =
                        opentune_attest::attest_image_with_reference(&*imp, &algo, &img, &refimg)
                            .map_err(|e| anyhow!("{e}"))?;
                    for b in ra.unverifiable() {
                        eprintln!(
                            "! {} cannot be verified (changed from the reference, rule unknown)",
                            b.name
                        );
                    }
                    ra.attestation
                }
                None => opentune_attest::attest_image_with(&*imp, &algo, &img)
                    .map_err(|e| anyhow!("{e}"))?,
            };
            let json = serde_json::to_string_pretty(&att)?;
            if let Some(out) = out {
                std::fs::write(&out, &json).map_err(|e| anyhow!("write {}: {e}", out.display()))?;
                println!(
                    "Attestation ({}) written to {} — satisfied={}",
                    att.algorithm,
                    out.display(),
                    att.satisfied
                );
            } else {
                println!("{json}");
            }
            if !att.satisfied {
                println!("! {}", att.note);
            }
        }
        ChecksumAction::Recheck {
            attestation,
            file,
            algo,
            reference,
        } => {
            let text = std::fs::read_to_string(&attestation)
                .with_context(|| format!("read {}", attestation.display()))?;
            let att: opentune_flashing::flash::ChecksumAttestation = serde_json::from_str(&text)
                .with_context(|| format!("parse attestation {}", attestation.display()))?;
            let img = std::fs::read(&file).with_context(|| format!("read {}", file.display()))?;
            let spec = algo.unwrap_or_else(|| att.algorithm.clone());
            let imp = ctx.require_checksum(&spec)?;
            let refimg = match &reference {
                Some(r) => Some(
                    std::fs::read(r).with_context(|| format!("read reference {}", r.display()))?,
                ),
                None => None,
            };
            let fresh = opentune_attest::recheck(&att, &*imp, &img, refimg.as_deref())
                .map_err(|e| anyhow!("attestation re-check failed: {e}"))?;
            println!(
                "Attestation re-check OK ({}): {}{}",
                fresh.algorithm,
                fresh.note,
                match &fresh.descriptor_sha256 {
                    Some(d) => format!("; descriptor sha256 {d}"),
                    None => String::new(),
                }
            );
        }
    }
    Ok(())
}
