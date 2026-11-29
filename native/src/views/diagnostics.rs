//! Diagnostics (Help group, Public tier): the in-app diagnostics-report
//! upload, and (added alongside) the local diagnostics-log viewer.
//!
//! This module mirrors the Tauri reference (`desktop/src-tauri/src/diagupload/`
//! and `ui/src/diagup.js`) with native's in-process model: there is no IPC
//! and no built-in HTTP endpoint. The transport is the build's
//! [`DiagnosticsSink`](crate::host::DiagnosticsSink); the payload and its
//! redaction are built by the shared [`report`] core logic (the same
//! `assemble` / `prepare` the Bench Debug panel uses), so nothing about the
//! payload or the redaction is duplicated here — this view only drives it.
//!
//! Every send needs consent: opt in, add a note, preview the EXACT redacted
//! payload (which includes a tail of the local diagnostics log), then Send.
//! The public build has no sink, so nothing is ever sent from it.

use super::debug::report;
use crate::host::{Host, JobHandle, NativeView, Tier, ViewGroup};
use crate::icons;
use crate::theme::{self, font, Tokens, DISPLAY_MEDIUM, MONO_MEDIUM};
use eframe::egui::{self, Margin, RichText, Ui};
use opentune_diag::diaglog;

/// Registration tier: Public (the log is local, and the upload is inert
/// without a configured sink), so the view is in every build.
pub const TIER: Tier = Tier::Public;

pub fn create() -> Box<dyn NativeView> {
    Box::new(DiagnosticsView::default())
}

/// What an uploaded report contains, shown before the first send.
const WHAT_IS_SENT: &str = "Only this machine's diagnostics log (errors, crashes, failed commands, \
    startup steps) and a short summary \u{2014} app version, build channel and OS \u{2014} plus your \
    note. Before anything is shown or sent, file paths, user and host names, IP and MAC addresses, \
    e-mail addresses, VINs, part and serial numbers and SecurityAccess seeds and keys are replaced \
    by markers, and long hex payloads are cut. Never sent: flash images, datalogs, definitions, CAN \
    captures or any other file you opened.";

struct HistItem {
    time: String,
    bytes: usize,
    status: String,
}

#[derive(Default)]
pub struct DiagnosticsView {
    note: String,
    /// "Allow sending diagnostics" (off by default, this session only): the
    /// extra opt-in on top of the per-send preview + click.
    allow_send: bool,
    /// The redacted report on screen, waiting for Send / Cancel.
    pending: Option<report::Pending>,
    /// Bytes of the pending / just-sent payload (for the history row).
    pending_bytes: usize,
    /// The report the user just clicked Send on (submitted next frame).
    send_now: Option<report::Pending>,
    upload_job: Option<JobHandle<String>>,
    upload_out: Option<Result<String, String>>,
    history: Vec<HistItem>,
}

impl NativeView for DiagnosticsView {
    fn id(&self) -> &str {
        "diagnostics"
    }
    fn label(&self) -> &str {
        "Diagnostics"
    }
    fn icon(&self) -> &str {
        icons::FIRST_AID
    }
    fn group(&self) -> ViewGroup {
        ViewGroup::Help
    }
    fn tier(&self) -> Tier {
        TIER
    }
    fn ui(&mut self, ui: &mut egui::Ui, host: &mut Host<'_>) {
        let t = *host.tokens();
        self.poll(host);
        theme::panel(
            ui,
            &t,
            "Diagnostics",
            |_ui| {},
            |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Frame::new()
                            .inner_margin(Margin::same(14))
                            .show(ui, |ui| {
                                crate::shell::topbar::help::strip(ui, &t, "diagnostics");
                                ui.add_space(theme::GAP);
                                self.upload_card(ui, &t, host);
                            });
                    });
            },
        );
        self.upload_modal(ui.ctx(), &t);
    }
}

// ---------------------------------------------------------------------------
// Pure helpers (unit-tested)
// ---------------------------------------------------------------------------

/// A byte count as `512 B` / `2.0 KiB` / `3.00 MiB`.
fn fmt_bytes(n: u64) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.1} KiB", n as f64 / 1024.0)
    } else {
        format!("{:.2} MiB", n as f64 / (1024.0 * 1024.0))
    }
}

// ---------------------------------------------------------------------------
// Small shared UI helpers (match the Debug view's conventions)
// ---------------------------------------------------------------------------

fn card(ui: &mut Ui, t: &Tokens, icon: &str, title: &str, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .fill(t.surface)
        .stroke(egui::Stroke::new(1.0, t.border))
        .corner_radius(egui::CornerRadius::same(theme::RADIUS_SM))
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(format!("{icon}  {title}"))
                    .font(font(DISPLAY_MEDIUM, 14.0))
                    .color(t.fg),
            );
            ui.add_space(6.0);
            add(ui);
        });
    ui.add_space(theme::GAP);
}

fn muted(ui: &mut Ui, t: &Tokens, s: &str) {
    ui.add(egui::Label::new(RichText::new(s).size(12.0).color(t.fg_faint)).wrap());
}

fn mono_line(ui: &mut Ui, s: &str, color: egui::Color32) {
    ui.add(egui::Label::new(RichText::new(s).font(font(MONO_MEDIUM, 12.0)).color(color)).wrap());
}

impl DiagnosticsView {
    fn poll(&mut self, host: &mut Host<'_>) {
        if let Some(p) = self.send_now.take() {
            self.upload_out = None;
            self.upload_job = Some(host.spawn_job("diagnostics upload", move |_| p.send()));
        }
        if let Some(r) = self.upload_job.as_mut().and_then(JobHandle::take) {
            self.upload_job = None;
            let status = match &r {
                Ok(id) => format!("sent: {id}"),
                Err(e) => format!("not sent: {e}"),
            };
            let time = diaglog::ts_from(std::time::SystemTime::now()).replacen('T', " ", 1);
            let time = time.strip_suffix('Z').map(str::to_string).unwrap_or(time);
            self.history.insert(
                0,
                HistItem {
                    time,
                    bytes: self.pending_bytes,
                    status,
                },
            );
            self.upload_out = Some(r);
        }
    }

    fn upload_card(&mut self, ui: &mut Ui, t: &Tokens, host: &mut Host<'_>) {
        card(ui, t, icons::CLOUD_ARROW_UP, "Diagnostics report", |ui| {
            let Some(sink) = host.diagnostics() else {
                muted(
                    ui,
                    t,
                    "This build has no upload target: nothing is ever sent. Use the log viewer to \
                     copy the records and share them yourself.",
                );
                return;
            };
            muted(
                ui,
                t,
                &format!(
                    "This build can send a report to {}. You see the redacted report and the \
                     destination first, every time; nothing is sent without your click.",
                    sink.destination()
                ),
            );
            ui.collapsing("What is sent", |ui| muted(ui, t, WHAT_IS_SENT));
            ui.add_space(4.0);
            ui.checkbox(&mut self.allow_send, "Allow sending diagnostics");
            ui.add(
                egui::TextEdit::multiline(&mut self.note)
                    .hint_text("What happened? (optional)")
                    .desired_rows(2)
                    .desired_width(f32::INFINITY),
            );
            let busy = self.upload_job.is_some() || self.send_now.is_some();
            ui.horizontal(|ui| {
                let can_preview = self.allow_send && !busy && self.pending.is_none();
                let preview = ui
                    .add_enabled_ui(can_preview, |ui| {
                        theme::button(
                            ui,
                            t,
                            Some(icons::MAGNIFYING_GLASS),
                            "Preview report\u{2026}",
                        )
                    })
                    .inner;
                if preview.clicked() {
                    let raw = report::assemble(
                        host.channel(),
                        &host.link(),
                        &self.note,
                        &[],
                        &report::log_tail_lines(report::PAYLOAD_LOG_RECORDS),
                    );
                    let p = report::prepare(sink, &raw, &report::redact_context());
                    self.pending_bytes = p.report.len();
                    self.pending = Some(p);
                }
                if busy {
                    ui.spinner();
                }
            });
            if !self.allow_send {
                muted(
                    ui,
                    t,
                    "Turn on \u{201c}Allow sending diagnostics\u{201d} to preview a report.",
                );
            }
            match &self.upload_out {
                Some(Ok(id)) => {
                    ui.label(RichText::new(format!("Sent: {id}")).color(t.ok));
                }
                Some(Err(e)) => {
                    ui.label(RichText::new(format!("Not sent: {e}")).color(t.crit));
                }
                None => {}
            }
            self.history_table(ui, t);
        });
    }

    fn history_table(&self, ui: &mut Ui, t: &Tokens) {
        if self.history.is_empty() {
            return;
        }
        ui.add_space(6.0);
        ui.label(
            RichText::new("Sent this session")
                .color(t.fg_dim)
                .size(12.0),
        );
        egui::Grid::new("diag-upload-history")
            .num_columns(3)
            .spacing([14.0, 4.0])
            .striped(true)
            .show(ui, |ui| {
                for h in &self.history {
                    ui.label(
                        RichText::new(&h.time)
                            .font(font(MONO_MEDIUM, 11.5))
                            .color(t.fg_dim),
                    );
                    ui.label(RichText::new(fmt_bytes(h.bytes as u64)).color(t.fg_dim));
                    let c = if h.status.starts_with("sent") {
                        t.ok
                    } else {
                        t.crit
                    };
                    ui.label(RichText::new(&h.status).color(c));
                    ui.end_row();
                }
            });
    }

    fn upload_modal(&mut self, ctx: &egui::Context, t: &Tokens) {
        let Some(p) = &self.pending else {
            return;
        };
        let (mut send, mut cancel) = (false, false);
        let r = egui::Modal::new(egui::Id::unique("diagnostics-upload-consent"))
            .frame(theme::panel_frame(t).inner_margin(Margin::same(18)))
            .show(ctx, |ui| {
                ui.set_width(560.0);
                ui.label(
                    RichText::new("Send this diagnostics report?")
                        .font(font(DISPLAY_MEDIUM, 16.0))
                        .color(t.fg),
                );
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Destination").color(t.fg_dim));
                    ui.label(
                        RichText::new(&p.destination)
                            .font(font(MONO_MEDIUM, 12.5))
                            .color(t.fg),
                    );
                });
                muted(
                    ui,
                    t,
                    "Below is exactly what is sent, after redaction (paths, user and host names, \
                     addresses, VINs, part numbers, seeds and keys).",
                );
                ui.add_space(4.0);
                egui::Frame::new()
                    .fill(t.surface2)
                    .inner_margin(Margin::same(8))
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .max_height(320.0)
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                mono_line(ui, &p.report, t.fg);
                            });
                    });
                ui.add_space(12.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::primary_button(ui, t, Some(icons::PAPER_PLANE_RIGHT), "Send")
                        .clicked()
                    {
                        send = true;
                    }
                    if theme::button(ui, t, None, "Cancel").clicked() {
                        cancel = true;
                    }
                });
            });
        if send {
            // Submitted at the start of the next frame (it needs the host).
            self.send_now = self.pending.take();
            ctx.request_repaint();
        } else if cancel || r.should_close() {
            self.pending = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_render_in_the_right_unit() {
        assert_eq!(fmt_bytes(512), "512 B");
        assert_eq!(fmt_bytes(2048), "2.0 KiB");
        assert_eq!(fmt_bytes(3 * 1024 * 1024), "3.00 MiB");
    }
}
