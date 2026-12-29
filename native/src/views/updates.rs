//! Updates (Help group, Public tier): the in-app self-updater's UI.
//!
//! A card that shows the running version and drives [`crate::updater`]: check
//! `latest.json`, download + verify the signed AppImage, then — behind an
//! explicit click and a confirm dialog — install and relaunch. Every step is
//! opt-in; nothing is fetched or installed on its own.
//!
//! The logic (HTTP, signature, version compare, self-replace) is all in
//! [`crate::updater`] and unit-tested there; this module only wires it to the
//! [`Host`] job runner and draws the states.

use crate::host::{Host, JobHandle, NativeView, Tier, ViewGroup};
use crate::icons;
use crate::shell::topbar::opener;
use crate::theme::{self, font, Tokens, Tone, DISPLAY_MEDIUM};
use crate::updater::{self, CheckOutcome, UpdateInfo};
use eframe::egui::{self, Margin, RichText, Ui};

/// Public: the check is read-only and the install is fully gated, so the view
/// is in every build.
pub const TIER: Tier = Tier::Public;

pub fn create() -> Box<dyn NativeView> {
    Box::new(UpdatesView::default())
}

/// The running native frontend version (its own version line; see
/// `docs/NATIVE-UPDATER.md` for how it relates to the release version).
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The host confirm key for "install and restart".
const CONFIRM_KEY: &str = "updates-install-restart";

#[derive(Default)]
pub struct UpdatesView {
    check_job: Option<JobHandle<CheckOutcome>>,
    download_job: Option<JobHandle<Vec<u8>>>,
    /// The last check result (what to show).
    outcome: Option<Result<CheckOutcome, String>>,
    /// A verified AppImage waiting for the install click.
    ready: Option<(UpdateInfo, Vec<u8>)>,
    /// The user asked to install; the confirm dialog is up.
    installing: bool,
    msg: Option<(Tone, String)>,
}

impl NativeView for UpdatesView {
    fn id(&self) -> &str {
        "updates"
    }
    fn label(&self) -> &str {
        "Updates"
    }
    fn icon(&self) -> &str {
        icons::DOWNLOAD
    }
    fn group(&self) -> ViewGroup {
        ViewGroup::Help
    }
    fn tier(&self) -> Tier {
        TIER
    }
    fn ui(&mut self, ui: &mut egui::Ui, host: &mut Host<'_>) {
        let t = *host.tokens();
        self.poll();
        self.drive_install(host);
        theme::panel(
            ui,
            &t,
            "Updates",
            |_ui| {},
            |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Frame::new()
                            .inner_margin(Margin::same(14))
                            .show(ui, |ui| {
                                crate::shell::topbar::help::strip(ui, &t, "updates");
                                ui.add_space(theme::GAP);
                                self.update_card(ui, &t, host);
                            });
                    });
            },
        );
    }
}

fn fmt_bytes(n: u64) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.1} KiB", n as f64 / 1024.0)
    } else {
        format!("{:.1} MiB", n as f64 / (1024.0 * 1024.0))
    }
}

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

/// Why the app must not restart now: installing ends the process, so it
/// would lose unsaved edits and cut off a running operation.
fn restart_blocker(host: &Host<'_>) -> Option<String> {
    if host.image_edited() {
        return Some("The opened dump has unsaved edits: save or revert them first.".into());
    }
    host.running()
        .map(|op| format!("'{op}' is still running: let it finish or stop it first."))
}

impl UpdatesView {
    /// Collect finished background jobs into the view's state.
    fn poll(&mut self) {
        if let Some(job) = &mut self.check_job {
            if let Some(r) = job.take() {
                self.outcome = Some(r);
                self.check_job = None;
            }
        }
        if let Some(job) = &mut self.download_job {
            if let Some(r) = job.take() {
                match r {
                    Ok(bytes) => {
                        let n = bytes.len() as u64;
                        if let Some(Ok(CheckOutcome::Available(info))) = &self.outcome {
                            self.ready = Some((info.clone(), bytes));
                            self.msg = Some((
                                Tone::Ok,
                                format!(
                                    "Downloaded and signature-verified ({}). Ready to install.",
                                    fmt_bytes(n)
                                ),
                            ));
                        }
                    }
                    Err(e) => self.msg = Some((Tone::Crit, e)),
                }
                self.download_job = None;
            }
        }
    }

    /// Run the confirm + install once the user clicked "Install and restart".
    fn drive_install(&mut self, host: &mut Host<'_>) {
        if !self.installing {
            return;
        }
        let version = match &self.ready {
            Some((info, _)) => info.version.clone(),
            None => {
                self.installing = false;
                return;
            }
        };
        let req = crate::host::ConfirmRequest {
            key: CONFIRM_KEY.to_string(),
            title: "Install update and restart?".to_string(),
            body: format!(
                "OpenTune will replace the running AppImage with v{version} and restart now. \
                 Saved files are not touched. An unsaved project or panel setting is lost."
            ),
            typed: None,
            confirm_label: "Install and restart".to_string(),
        };
        match host.confirm(req) {
            crate::host::ConfirmResult::Pending => {}
            crate::host::ConfirmResult::Declined => self.installing = false,
            crate::host::ConfirmResult::Accepted(_ack) => {
                self.installing = false;
                // Checked again: an operation may have started meanwhile.
                if let Some(why) = restart_blocker(host) {
                    self.msg = Some((Tone::Warn, format!("Not installed. {why}")));
                    return;
                }
                let bytes = self
                    .ready
                    .as_ref()
                    .map(|(_, b)| b.clone())
                    .unwrap_or_default();
                // On success this never returns (the process re-execs). An
                // error leaves the running app exactly as it was.
                if let Err(e) = updater::install_and_relaunch(&bytes) {
                    self.msg = Some((
                        Tone::Crit,
                        format!("Install failed; nothing was changed: {e}"),
                    ));
                }
            }
        }
    }

    fn start_check(&mut self, host: &Host<'_>) {
        self.outcome = None;
        self.ready = None;
        self.msg = None;
        self.check_job = Some(host.spawn_job("Checking for updates", |sink| {
            sink.set(0.3, "Contacting the release server\u{2026}".to_string());
            let fetcher = updater::HttpFetcher::new();
            updater::check(&fetcher, VERSION)
        }));
    }

    fn start_download(&mut self, host: &Host<'_>, info: UpdateInfo) {
        self.msg = None;
        self.ready = None;
        self.download_job = Some(host.spawn_job("Downloading update", move |sink| {
            let fetcher = updater::HttpFetcher::new();
            let progress = |done: u64, total: Option<u64>| match total {
                Some(tot) if tot > 0 => sink.set(
                    done as f32 / tot as f32,
                    format!("{} / {}", fmt_bytes(done), fmt_bytes(tot)),
                ),
                _ => sink.set(0.0, format!("{} downloaded", fmt_bytes(done))),
            };
            updater::download_verified(&fetcher, &info, &progress)
        }));
    }

    fn update_card(&mut self, ui: &mut Ui, t: &Tokens, host: &mut Host<'_>) {
        card(ui, t, icons::DOWNLOAD, "Software update", |ui| {
            let is_appimage = updater::current_appimage_path().is_some();
            muted(
                ui,
                t,
                "Checks the project's signed release manifest, downloads the Linux AppImage and \
                 verifies its signature against OpenTune's published key before installing. \
                 Nothing is downloaded or installed until you click.",
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Current version").color(t.fg_dim));
                ui.label(
                    RichText::new(format!("v{VERSION}"))
                        .font(font(theme::MONO_MEDIUM, 12.5))
                        .color(t.fg),
                );
            });
            ui.add_space(6.0);

            let checking = self.check_job.is_some();
            let downloading = self.download_job.is_some();
            let busy = checking || downloading || self.installing;

            ui.horizontal(|ui| {
                if ui
                    .add_enabled_ui(!busy, |ui| {
                        theme::button(ui, t, Some(icons::ARROWS_CLOCKWISE), "Check for updates")
                    })
                    .inner
                    .clicked()
                {
                    self.start_check(host);
                }
                if checking {
                    ui.spinner();
                    ui.label(RichText::new("Checking\u{2026}").color(t.fg_dim));
                }
            });

            if !is_appimage {
                ui.add_space(6.0);
                muted(
                    ui,
                    t,
                    "This build is not an AppImage, so it cannot replace itself. You can still \
                     check, then download the new AppImage from the releases page.",
                );
                if theme::button(ui, t, Some(icons::ARROW_SQUARE_OUT), "Open releases page")
                    .clicked()
                {
                    if let Err(e) = opener::open_url(updater::RELEASES_URL) {
                        self.msg = Some((Tone::Warn, e));
                    }
                }
            }

            // The check result (cloned so the card can call &mut self helpers).
            let outcome = self.outcome.clone();
            match &outcome {
                Some(Ok(CheckOutcome::UpToDate { current })) => {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!("{}  Up to date (v{current}).", icons::CHECK_CIRCLE))
                            .color(t.ok),
                    );
                }
                Some(Ok(CheckOutcome::Available(info))) => {
                    let info = info.clone();
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!(
                            "{}  Update available: v{}",
                            icons::SPARKLE,
                            info.version
                        ))
                        .font(font(DISPLAY_MEDIUM, 13.5))
                        .color(t.accent),
                    );
                    if !info.pub_date.is_empty() {
                        muted(ui, t, &format!("Released {}", info.pub_date));
                    }
                    if !info.notes.is_empty() {
                        ui.add_space(4.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(info.notes.trim()).size(12.0).color(t.fg_dim),
                            )
                            .wrap(),
                        );
                    }
                    ui.add_space(6.0);
                    self.available_actions(ui, t, host, &info, downloading, is_appimage);
                }
                Some(Err(e)) => {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!("{}  Check failed: {e}", icons::CLOUD_X))
                            .color(t.crit),
                    );
                }
                None => {}
            }

            if let Some((tone, m)) = &self.msg {
                ui.add_space(6.0);
                let c = match tone {
                    Tone::Ok => t.ok,
                    Tone::Crit => t.crit,
                    Tone::Warn => t.warn,
                    _ => t.fg_dim,
                };
                ui.add(egui::Label::new(RichText::new(m).size(12.0).color(c)).wrap());
            }
        });
    }

    fn available_actions(
        &mut self,
        ui: &mut Ui,
        t: &Tokens,
        host: &mut Host<'_>,
        info: &UpdateInfo,
        downloading: bool,
        is_appimage: bool,
    ) {
        if downloading {
            let (frac, msg) = self
                .download_job
                .as_ref()
                .map(|j| j.progress())
                .unwrap_or_default();
            ui.add(egui::ProgressBar::new(frac).show_percentage().animate(true));
            if !msg.is_empty() {
                muted(ui, t, &msg);
            }
            return;
        }
        let ready = self.ready.is_some();
        ui.horizontal(|ui| {
            if !ready
                && ui
                    .add_enabled_ui(!self.installing, |ui| {
                        theme::button(ui, t, Some(icons::DOWNLOAD_SIMPLE), "Download and verify")
                    })
                    .inner
                    .clicked()
            {
                self.start_download(host, info.clone());
            }
            if ready && is_appimage {
                if theme::primary_button(ui, t, Some(icons::ROCKET), "Install and restart")
                    .clicked()
                {
                    match restart_blocker(host) {
                        Some(why) => self.msg = Some((Tone::Warn, format!("Not installed. {why}"))),
                        None => self.installing = true,
                    }
                }
                if theme::button(ui, t, None, "Discard download").clicked() {
                    self.ready = None;
                    self.msg = None;
                }
            } else if ready && !is_appimage {
                muted(
                    ui,
                    t,
                    "Verified, but this build cannot self-install (not an AppImage).",
                );
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_formatting() {
        assert_eq!(fmt_bytes(512), "512 B");
        assert_eq!(fmt_bytes(1536), "1.5 KiB");
        assert_eq!(fmt_bytes(5 * 1024 * 1024), "5.0 MiB");
    }

    /// Restarting is refused while it would lose edits or cut off a job, also
    /// when the job started after the question was asked.
    #[test]
    fn install_is_refused_while_edits_are_unsaved_or_a_job_runs() {
        use crate::host::DiagTarget;
        let mut fx = crate::views::coding::simkit::Fixture::new("updates");
        let t = DiagTarget::ENGINE;
        assert_eq!(fx.host(t, |h| restart_blocker(h)), None);
        let why = fx.host(t, |h| {
            h.image_edited = true;
            restart_blocker(h)
        });
        assert!(why.unwrap().contains("unsaved edits"));

        let info = UpdateInfo {
            version: "9.9.9".into(),
            notes: String::new(),
            pub_date: String::new(),
            url: String::new(),
            signature: String::new(),
        };
        let mut v = UpdatesView {
            ready: Some((info, vec![1])),
            installing: true,
            ..Default::default()
        };
        fx.host(t, |h| v.drive_install(h));
        assert!(v.installing, "waiting for the answer");
        let (stop, wait) = std::sync::mpsc::channel::<()>();
        let _job = fx.jobs.spawn("ECU write", move |_| {
            let _ = wait.recv();
            Ok(())
        });
        fx.confirms.answer(CONFIRM_KEY, true);
        fx.host(t, |h| v.drive_install(h));
        let (_, msg) = v.msg.clone().unwrap();
        assert!(msg.contains("'ECU write' is still running"), "{msg}");
        assert!(!v.installing && v.ready.is_some());
        drop(stop);
    }

    #[test]
    fn view_identity_and_default_state() {
        let v = UpdatesView::default();
        assert_eq!(v.id(), "updates");
        assert_eq!(v.group(), ViewGroup::Help);
        assert_eq!(v.tier(), Tier::Public);
        assert!(v.check_job.is_none() && v.download_job.is_none() && v.ready.is_none());
    }
}
