//! Guided tasks: step-by-step OFFLINE wizards for a non-expert, over engines
//! the app already has (roadmap APP-09).
//!
//! * **Check a .bin before you flash** — identify the file, verify its
//!   checksums, a plain-language verdict (Analyze bin's report).
//! * **Compare stock vs tuned** — two files, a suggested definition, which
//!   maps changed and what that means (Compare's diff).
//! * **Import a definition** — read an XDF / A2L, check its maps fit the
//!   open dump, add it for this session (the Maps view's import).
//!
//! Offline and read-only: files are read in host jobs, nothing is sent to an
//! adapter and nothing is written to disk. The only effects are
//! [`HostAction`]s the other views already offer (open an image, select a
//! definition / map, add a session definition, switch view). The car-facing
//! "Check my car" wizard stays its own Bench view (`wizard`); this view only
//! links to it on builds that register it. The wording lives in [`model`]
//! (pure, unit-tested).

mod model;
#[cfg(test)]
mod tests;

use crate::host::{DataRoot, Host, HostAction, JobHandle, NativeView, Tier, ViewGroup};
use crate::icons;
use crate::theme::{self, font, Tokens, Tone, MONO_MEDIUM, UI_STRONG};
use crate::views::analyze::report::{self, Catalog, Report};
use crate::views::analyze::write::read_limited;
use crate::views::compare::diff::{self, Outcome, Side};
use crate::views::maps::{self, Imported};
use eframe::egui::{self, Margin, RichText, Ui, Vec2};
use model::{CompareFacts, Finding, Level, PrecheckFacts, SideFacts, Steps, Task};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Registration tier, read before the view is built. Public: offline only
/// (files in, nothing written, no adapter), over the Analyze bin / Compare /
/// Maps-import engines, which are Public themselves.
pub const TIER: Tier = Tier::Public;

pub fn create() -> Box<dyn NativeView> {
    Box::new(GuidedView::default())
}

/// Compare's defaults (merge gap, shortest region).
const GAP: usize = 16;
const MIN_LEN: usize = 8;
/// Changed maps listed in the Changes step.
const MAX_CHANGED: usize = 12;
/// Imported maps listed in the preview.
const MAX_PREVIEW: usize = 12;

const IMAGE_FILTER: (&str, &[&str]) = ("ECU image", &["bin", "ori", "mod", "hex", "rom"]);
const ALL_FILTER: (&str, &[&str]) = ("All", &["*"]);

fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.display().to_string())
}

fn side_name(s: &Side, host: &Host<'_>) -> String {
    match s {
        Side::Opened => host
            .image_path()
            .map(file_name)
            .unwrap_or_else(|| "opened dump".into()),
        Side::File(p) => file_name(p),
    }
}

/// The bytes of `side`: the opened dump now, a file later (in the job).
fn opened_bytes(side: &Side, host: &Host<'_>) -> Result<Option<Vec<u8>>, String> {
    match side {
        Side::Opened => host
            .image()
            .map(|b| Some(b.to_vec()))
            .ok_or_else(|| "No dump is open in the Flash view.".to_string()),
        Side::File(_) => Ok(None),
    }
}

fn load(side: &Side, bytes: Option<Vec<u8>>) -> Result<Vec<u8>, String> {
    match (bytes, side) {
        (Some(b), _) => Ok(b),
        (None, Side::File(p)) => read_limited(p, "file"),
        (None, Side::Opened) => Err("no dump is open".into()),
    }
}

fn tone(l: Level) -> Tone {
    match l {
        Level::Ok => Tone::Ok,
        Level::Info => Tone::Muted,
        Level::Warn => Tone::Warn,
        Level::Bad => Tone::Crit,
    }
}

// ---------------------------------------------------------------------------
// Task state
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Precheck {
    steps: Steps,
    src: Option<Side>,
    /// The number on the ECU's label / read from the car (optional).
    label: String,
    catalog: Option<Catalog>,
    job: Option<JobHandle<(Report, Catalog)>>,
    report: Option<Report>,
    /// The opened dump had unsaved edits when it was checked.
    edited: bool,
    error: Option<String>,
}

impl Precheck {
    fn facts(&self) -> Option<PrecheckFacts> {
        self.report
            .as_ref()
            .map(|r| PrecheckFacts::from_report(r, self.edited))
    }

    fn start(&mut self, host: &Host<'_>) {
        let Some(src) = self.src.clone() else { return };
        let bytes = match opened_bytes(&src, host) {
            Ok(b) => b,
            Err(e) => {
                self.error = Some(e);
                return;
            }
        };
        self.edited = src == Side::Opened && host.image_edited();
        let name = side_name(&src, host);
        let file = match &src {
            Side::File(p) => Some(p.clone()),
            Side::Opened => None,
        };
        let defs = host.definitions().to_vec();
        let resolvers = host.checksums.to_vec();
        let catalog = self.catalog.clone();
        let dir = host.data_dir(DataRoot::Catalog).map(Path::to_path_buf);
        self.error = None;
        self.report = None;
        self.job = Some(host.spawn_job("Check a .bin", move |p| {
            let catalog = match catalog {
                Some(c) => c,
                None => {
                    p.set(0.05, "loading the vehicle catalog");
                    report::load_catalog(dir.as_deref())
                }
            };
            p.set(0.3, format!("reading {name}"));
            let bytes = load(&src, bytes)?;
            if p.cancelled() {
                return Err("cancelled".into());
            }
            p.set(0.5, "identifying and verifying checksums");
            let rep = report::analyze(&report::Input {
                name,
                file,
                bytes,
                defs,
                catalog: catalog.clone(),
                resolvers,
                algo: None,
            });
            Ok((rep, catalog))
        }));
    }

    fn poll(&mut self) {
        if let Some(r) = self.job.as_mut().and_then(JobHandle::take) {
            self.job = None;
            match r {
                Ok((rep, cat)) => {
                    self.catalog = Some(cat);
                    self.report = Some(rep);
                    self.steps.advance(Task::Precheck.steps().len());
                }
                Err(e) => self.error = Some(e),
            }
        }
    }
}

/// Both files read and identified (the Definition step's input).
struct Pair {
    stock: (String, Side, Vec<u8>),
    tuned: (String, Side, Vec<u8>),
    sf: SideFacts,
    tf: SideFacts,
    /// Definition ids suggested by the stock file's identification.
    suggested: Vec<String>,
}

#[derive(Default)]
struct CompareTask {
    steps: Steps,
    stock: Option<Side>,
    tuned: Option<Side>,
    prep: Option<JobHandle<Pair>>,
    pair: Option<Pair>,
    /// The definition to compare against (`None`: changed regions only).
    def_id: Option<String>,
    job: Option<JobHandle<Outcome>>,
    out: Option<Outcome>,
    facts: Option<CompareFacts>,
    error: Option<String>,
}

impl CompareTask {
    fn busy(&self) -> bool {
        self.prep.is_some() || self.job.is_some()
    }

    fn identify(&mut self, host: &Host<'_>) {
        let (Some(s), Some(t)) = (self.stock.clone(), self.tuned.clone()) else {
            return;
        };
        let (sb, tb) = match (opened_bytes(&s, host), opened_bytes(&t, host)) {
            (Ok(a), Ok(b)) => (a, b),
            (Err(e), _) | (_, Err(e)) => {
                self.error = Some(e);
                return;
            }
        };
        let (sn, tn) = (side_name(&s, host), side_name(&t, host));
        let defs = host.definitions().to_vec();
        let resolvers = host.checksums.to_vec();
        self.error = None;
        self.pair = None;
        self.prep = Some(host.spawn_job("Compare: identify", move |p| {
            p.set(0.1, format!("reading {sn}"));
            let a = load(&s, sb)?;
            p.set(0.3, format!("reading {tn}"));
            let b = load(&t, tb)?;
            if p.cancelled() {
                return Err("cancelled".into());
            }
            let rep = |name: &str, bytes: &[u8]| {
                report::analyze(&report::Input {
                    name: name.to_string(),
                    file: None,
                    bytes: bytes.to_vec(),
                    defs: defs.clone(),
                    catalog: Catalog::default(),
                    resolvers: resolvers.clone(),
                    algo: None,
                })
            };
            p.set(0.5, "identifying the stock file");
            let ra = rep(&sn, &a);
            p.set(0.75, "identifying the tuned file");
            let rb = rep(&tn, &b);
            Ok(Pair {
                sf: SideFacts::from_report(&ra),
                tf: SideFacts::from_report(&rb),
                suggested: ra.defs.iter().map(|d| d.id.clone()).collect(),
                stock: (sn, s, a),
                tuned: (tn, t, b),
            })
        }));
    }

    fn compare(&mut self, host: &Host<'_>) {
        let Some(pair) = &self.pair else { return };
        let def = self
            .def_id
            .as_ref()
            .and_then(|id| host.definitions().iter().find(|d| &d.id == id))
            .cloned();
        let (stock, tuned) = (pair.stock.clone(), pair.tuned.clone());
        self.error = None;
        self.out = None;
        self.facts = None;
        self.job = Some(host.spawn_job("Compare", move |p| {
            p.set(0.3, "comparing");
            Ok(diff::run(stock, tuned, def, GAP, MIN_LEN))
        }));
    }

    fn poll(&mut self, host: &Host<'_>) {
        let len = Task::Compare.steps().len();
        if let Some(r) = self.prep.as_mut().and_then(JobHandle::take) {
            self.prep = None;
            match r {
                Ok(pair) => {
                    // The first suggestion the app has, else the selected one.
                    self.def_id = pair
                        .suggested
                        .iter()
                        .find(|id| host.definitions().iter().any(|d| &d.id == *id))
                        .cloned()
                        .or_else(|| host.definition().map(|d| d.id.clone()));
                    self.pair = Some(pair);
                    self.steps.advance(len);
                }
                Err(e) => self.error = Some(e),
            }
        }
        if let Some(r) = self.job.as_mut().and_then(JobHandle::take) {
            self.job = None;
            match r {
                Ok(out) => {
                    if let Some(pair) = &self.pair {
                        self.facts =
                            Some(CompareFacts::new(pair.sf.clone(), pair.tf.clone(), &out));
                    }
                    self.out = Some(out);
                    self.steps.advance(len);
                }
                Err(e) => self.error = Some(e),
            }
        }
    }
}

#[derive(Default)]
struct ImportTask {
    steps: Steps,
    path: Option<PathBuf>,
    /// A2L only: the CPU base address (hex), subtracted from every address.
    base: String,
    /// A base was applied to the current import.
    based: bool,
    job: Option<JobHandle<Imported>>,
    imp: Option<Imported>,
    /// The id of the definition added to the session.
    added: Option<String>,
    error: Option<String>,
}

impl ImportTask {
    fn start(&mut self, host: &Host<'_>) {
        let Some(path) = self.path.clone() else {
            return;
        };
        let base = if self.base.trim().is_empty() {
            None
        } else {
            match maps::parse_hex(&self.base) {
                Ok(b) => Some(b),
                Err(e) => {
                    self.error = Some(e);
                    return;
                }
            }
        };
        self.based = base.is_some();
        self.error = None;
        self.imp = None;
        self.added = None;
        self.job = Some(host.spawn_job("Import a definition", move |p| {
            p.set(0.3, format!("reading {}", file_name(&path)));
            maps::import_file(&path, base)
        }));
    }

    fn poll(&mut self) {
        if let Some(r) = self.job.as_mut().and_then(JobHandle::take) {
            self.job = None;
            match r {
                Ok(imp) => {
                    self.imp = Some(imp);
                    self.steps.advance(Task::Import.steps().len());
                }
                Err(e) => self.error = Some(e),
            }
        }
    }

    /// Add the import to the session and select it (nothing is written).
    fn add(&mut self, host: &mut Host<'_>) {
        let (Some(path), Some(imp)) = (&self.path, &self.imp) else {
            return;
        };
        let def = maps::imported_def(path, imp);
        let id = def.id.clone();
        host.act(HostAction::AddDefinition(Box::new(def)));
        host.act(HostAction::SelectDefinition(id.clone()));
        host.status(format!("definition '{id}' added for this session"));
        self.added = Some(id);
    }
}

// ---------------------------------------------------------------------------
// The view
// ---------------------------------------------------------------------------

#[derive(Default)]
pub struct GuidedView {
    task: Option<Task>,
    pre: Precheck,
    cmp: CompareTask,
    imp: ImportTask,
}

impl NativeView for GuidedView {
    fn id(&self) -> &str {
        "guided"
    }
    fn label(&self) -> &str {
        "Guided tasks"
    }
    fn icon(&self) -> &str {
        icons::SIGNPOST
    }
    fn group(&self) -> ViewGroup {
        ViewGroup::Calibration
    }
    fn tier(&self) -> Tier {
        TIER
    }
    fn ui(&mut self, ui: &mut egui::Ui, host: &mut Host<'_>) {
        self.pre.poll();
        self.cmp.poll(host);
        self.imp.poll();
        let t = *host.tokens();
        egui::ScrollArea::vertical()
            .id_salt("guided-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(Margin::same(theme::GAP as i8))
                    .show(ui, |ui| match self.task {
                        None => self.picker_ui(ui, &t, host),
                        Some(task) => self.task_ui(ui, &t, host, task),
                    });
            });
        if self.busy() {
            ui.ctx().request_repaint_after(Duration::from_millis(150));
        }
    }
}

impl GuidedView {
    fn busy(&self) -> bool {
        self.pre.job.is_some() || self.cmp.busy() || self.imp.job.is_some()
    }

    fn steps_mut(&mut self, task: Task) -> &mut Steps {
        match task {
            Task::Precheck => &mut self.pre.steps,
            Task::Compare => &mut self.cmp.steps,
            Task::Import => &mut self.imp.steps,
        }
    }

    fn picker_ui(&mut self, ui: &mut Ui, t: &Tokens, host: &mut Host<'_>) {
        card(ui, t, |ui| {
            ui.label(
                RichText::new("Guided tasks")
                    .font(font(theme::DISPLAY_MEDIUM, 15.0))
                    .color(t.fg),
            );
            dim(
                ui,
                t,
                "Step-by-step help for common jobs on files. Everything here works \
                 offline: nothing is sent to a car and no file is changed.",
            );
        });
        for task in Task::ALL {
            ui.add_space(theme::GAP);
            card(ui, t, |ui| {
                ui.label(
                    RichText::new(task.title())
                        .font(font(UI_STRONG, 13.5))
                        .color(t.fg),
                );
                dim(ui, t, task.blurb());
                ui.add_space(6.0);
                if theme::primary_button(ui, t, Some(icons::ARROW_RIGHT), "Start").clicked() {
                    self.task = Some(task);
                }
            });
        }
        if host.bench_enabled() {
            ui.add_space(theme::GAP);
            card(ui, t, |ui| {
                ui.label(
                    RichText::new("Check my car")
                        .font(font(UI_STRONG, 13.5))
                        .color(t.fg),
                );
                dim(
                    ui,
                    t,
                    "The read-only health check of a car over an adapter (Bench). It has its \
                     own view.",
                );
                ui.add_space(6.0);
                if theme::button(ui, t, Some(icons::CAR), "Open Check my car").clicked() {
                    host.act(HostAction::ShowView("wizard".into()));
                }
            });
        }
    }

    fn task_ui(&mut self, ui: &mut Ui, t: &Tokens, host: &mut Host<'_>, task: Task) {
        let busy = self.busy();
        card(ui, t, |ui| {
            ui.horizontal(|ui| {
                if theme::icon_button(ui, t, icons::ARROW_LEFT, "All guided tasks").clicked() {
                    self.task = None;
                }
                ui.label(
                    RichText::new(task.title())
                        .font(font(theme::DISPLAY_MEDIUM, 15.0))
                        .color(t.fg),
                );
            });
            dim(ui, t, task.blurb());
            ui.add_space(8.0);
            let steps = self.steps_mut(task);
            step_bar(ui, t, task, steps, busy);
        });
        if self.task.is_none() {
            return;
        }
        ui.add_space(theme::GAP);
        card(ui, t, |ui| {
            let cur = self.steps_mut(task).current;
            ui.label(
                RichText::new(format!("{}. {}", cur + 1, task.steps()[cur]))
                    .font(font(UI_STRONG, 13.5))
                    .color(t.fg),
            );
            ui.add_space(4.0);
            match task {
                Task::Precheck => self.precheck_ui(ui, t, host, cur),
                Task::Compare => self.compare_ui(ui, t, host, cur),
                Task::Import => self.import_ui(ui, t, host, cur),
            }
        });
    }

    // -- Check a .bin before you flash ----------------------------------------

    fn precheck_ui(&mut self, ui: &mut Ui, t: &Tokens, host: &mut Host<'_>, cur: usize) {
        let p = &mut self.pre;
        match cur {
            0 => {
                dim(ui, t, "Which file do you want to check?");
                let before = p.src.clone();
                source_picker(ui, t, host, "pre-src", "File to check", &mut p.src);
                ui.add_space(6.0);
                dim(
                    ui,
                    t,
                    "Optional: the part or software number on your ECU's label, or read \
                     from the car. The check then tells you whether the file matches it.",
                );
                let r = ui.add(
                    egui::TextEdit::singleline(&mut p.label)
                        .hint_text("e.g. 0281 010 123 or 1037351289")
                        .desired_width(260.0),
                );
                if p.src != before || r.changed() {
                    p.steps.reset_from(0);
                }
                ui.add_space(8.0);
                let running = p.job.is_some();
                if run_button(ui, t, p.src.is_some() && !running, "Check it") {
                    p.start(host);
                }
                job_line(ui, t, p.job.as_ref());
                error_line(ui, t, p.error.as_deref());
            }
            1 => {
                let Some(r) = &p.report else { return };
                let mut rows = vec![
                    ("File".to_string(), format!("{} ({} bytes)", r.name, r.size)),
                    ("Family".into(), family_text(r)),
                ];
                if let Some((part, _)) = &r.part {
                    rows.push(("Part number".into(), part.clone()));
                }
                for id in r.identity.iter().filter(|i| i.kind != "vin").take(4) {
                    rows.push((report::kind_label(id.kind).to_string(), id.value.clone()));
                }
                if let Some(c) = r.catalog.first() {
                    rows.push(("Vehicle catalog".into(), format!("{} {}", c.make, c.models)));
                }
                kv_grid(ui, t, "pre-id", &rows);
                ui.add_space(6.0);
                let facts = p.facts().unwrap_or_default();
                findings_ui(ui, t, &model::identify_findings(&facts, &p.label));
                next_button(ui, t, &mut p.steps, Task::Precheck);
            }
            2 => {
                let Some(r) = &p.report else { return };
                if let Some(ck) = &r.checksum {
                    faint(ui, t, &format!("Algorithm {} ({})", ck.algo, ck.why));
                    if let Ok(blocks) = &ck.blocks {
                        egui::Grid::new("pre-ck")
                            .num_columns(4)
                            .spacing(Vec2::new(14.0, 3.0))
                            .show(ui, |ui| {
                                for h in ["Block", "Stored", "Computed", ""] {
                                    ui.label(RichText::new(h).small().color(t.fg_faint));
                                }
                                ui.end_row();
                                for b in blocks.iter().take(32) {
                                    ui.label(RichText::new(&b.name).color(t.fg));
                                    ui.label(mono(format!("{:X}", b.stored), t));
                                    ui.label(mono(format!("{:X}", b.computed), t));
                                    theme::pill(
                                        ui,
                                        t,
                                        if b.ok { "OK" } else { "BAD" },
                                        if b.ok { Tone::Ok } else { Tone::Crit },
                                        false,
                                    );
                                    ui.end_row();
                                }
                            });
                    }
                    ui.add_space(6.0);
                }
                let facts = p.facts().unwrap_or_default();
                findings_ui(ui, t, &model::checksum_findings(&facts));
                next_button(ui, t, &mut p.steps, Task::Precheck);
            }
            _ => {
                let Some(facts) = p.facts() else { return };
                let all = model::precheck_findings(&facts, &p.label);
                verdict_ui(ui, t, Task::Precheck, &all);
                ui.add_space(4.0);
                faint(ui, t, model::PRECHECK_DISCLAIMER);
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    if let Some(Side::File(path)) = &p.src {
                        let ok = !host.image_edited();
                        let r = ui
                            .add_enabled_ui(ok, |ui| {
                                theme::button(ui, t, Some(icons::FOLDER_OPEN), "Open in Flash view")
                            })
                            .inner;
                        let r = if ok {
                            r
                        } else {
                            r.on_disabled_hover_text("The opened dump has unsaved edits.")
                        };
                        if r.clicked() {
                            host.act(HostAction::OpenImage(path.clone()));
                        }
                    }
                    if theme::button(
                        ui,
                        t,
                        Some(icons::MAGNIFYING_GLASS),
                        "Full report in Analyze bin",
                    )
                    .clicked()
                    {
                        host.act(HostAction::ShowView("analyze".into()));
                    }
                    if theme::button(ui, t, Some(icons::COPY), "Copy summary").clicked() {
                        ui.ctx().copy_text(model::summary_markdown(
                            Task::Precheck,
                            &all,
                            model::PRECHECK_DISCLAIMER,
                        ));
                        host.status("summary copied");
                    }
                });
            }
        }
    }

    // -- Compare stock vs tuned -------------------------------------------------

    fn compare_ui(&mut self, ui: &mut Ui, t: &Tokens, host: &mut Host<'_>, cur: usize) {
        let c = &mut self.cmp;
        match cur {
            0 => {
                dim(ui, t, "The original (stock) file:");
                let before = (c.stock.clone(), c.tuned.clone());
                source_picker(ui, t, host, "cmp-stock", "Stock image", &mut c.stock);
                ui.add_space(6.0);
                dim(ui, t, "The modified (tuned) file:");
                source_picker(ui, t, host, "cmp-tuned", "Tuned image", &mut c.tuned);
                if (c.stock.clone(), c.tuned.clone()) != before {
                    c.steps.reset_from(0);
                }
                ui.add_space(8.0);
                let same = c.stock.is_some() && c.stock == c.tuned;
                if same {
                    faint(ui, t, "Choose two different files.");
                }
                let ready = c.stock.is_some() && c.tuned.is_some() && !same && !c.busy();
                if run_button(ui, t, ready, "Next: identify both") {
                    c.identify(host);
                }
                job_line(ui, t, c.prep.as_ref());
                error_line(ui, t, c.error.as_deref());
            }
            1 => {
                let Some(pair) = &c.pair else { return };
                kv_grid(
                    ui,
                    t,
                    "cmp-sides",
                    &[
                        ("Stock".into(), side_text(&pair.sf)),
                        ("Tuned".into(), side_text(&pair.tf)),
                    ],
                );
                ui.add_space(6.0);
                findings_ui(ui, t, &model::pair_findings(&pair.sf, &pair.tf));
                ui.add_space(6.0);
                dim(
                    ui,
                    t,
                    "Choose the definition that describes the stock file's maps. Without one, \
                     only the changed byte ranges are compared.",
                );
                let defs = host.definitions();
                let label = |id: &Option<String>| match id {
                    None => "None (changed regions only)".to_string(),
                    Some(id) => {
                        let name = defs
                            .iter()
                            .find(|d| &d.id == id)
                            .map_or(id.as_str(), |d| d.name.as_str());
                        if pair.suggested.contains(id) {
                            format!("{name} (suggested)")
                        } else {
                            name.to_string()
                        }
                    }
                };
                let before = c.def_id.clone();
                egui::ComboBox::from_id_salt("cmp-def")
                    .width(360.0)
                    .selected_text(label(&c.def_id))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut c.def_id, None, label(&None));
                        let sug = pair
                            .suggested
                            .iter()
                            .filter(|id| defs.iter().any(|d| &d.id == *id));
                        let rest = defs
                            .iter()
                            .filter(|d| !d.maps.is_empty() && !pair.suggested.contains(&d.id))
                            .map(|d| &d.id);
                        for id in sug.chain(rest) {
                            let v = Some(id.clone());
                            let l = label(&v);
                            ui.selectable_value(&mut c.def_id, v, l);
                        }
                    });
                if c.def_id != before {
                    c.steps.reset_from(1);
                }
                ui.add_space(8.0);
                if run_button(ui, t, !c.busy(), "Compare") {
                    c.compare(host);
                }
                job_line(ui, t, c.job.as_ref());
                error_line(ui, t, c.error.as_deref());
            }
            2 => {
                let (Some(out), Some(x)) = (&c.out, &c.facts) else {
                    return;
                };
                let mut rows = vec![
                    ("Changed bytes".to_string(), x.diff_bytes.to_string()),
                    ("Changed regions".into(), x.regions.to_string()),
                ];
                if let Some(d) = &x.def {
                    rows.push((
                        "Maps changed".into(),
                        format!("{} of {} ({d})", x.changed.len(), x.maps_total),
                    ));
                }
                kv_grid(ui, t, "cmp-stats", &rows);
                if !x.changed.is_empty() {
                    ui.add_space(6.0);
                    let mut open = None;
                    egui::Grid::new("cmp-maps")
                        .num_columns(4)
                        .spacing(Vec2::new(14.0, 3.0))
                        .show(ui, |ui| {
                            for h in ["Map", "Cells changed", "Largest change", ""] {
                                ui.label(RichText::new(h).small().color(t.fg_faint));
                            }
                            ui.end_row();
                            for m in x.changed.iter().take(MAX_CHANGED) {
                                ui.label(RichText::new(&m.name).color(t.fg));
                                ui.label(mono(m.cells.to_string(), t));
                                ui.label(mono(
                                    format!("{} {}", crate::image::fmt_val(m.d_max), m.unit),
                                    t,
                                ));
                                if ui.small_button("Show in Flash").clicked() {
                                    open = Some(m.idx);
                                }
                                ui.end_row();
                            }
                        });
                    if x.changed.len() > MAX_CHANGED {
                        faint(
                            ui,
                            t,
                            &format!(
                                "… and {} more: the Compare view lists them all.",
                                x.changed.len() - MAX_CHANGED
                            ),
                        );
                    }
                    if let Some(idx) = open {
                        show_tuned_map(host, out, idx);
                    }
                }
                next_button(ui, t, &mut c.steps, Task::Compare);
            }
            _ => {
                let Some(x) = &c.facts else { return };
                let all = model::compare_findings(x);
                verdict_ui(ui, t, Task::Compare, &all);
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    if theme::button(ui, t, Some(icons::GIT_DIFF), "Open the Compare view")
                        .clicked()
                    {
                        host.act(HostAction::ShowView("compare".into()));
                    }
                    if theme::button(ui, t, Some(icons::COPY), "Copy summary").clicked() {
                        ui.ctx()
                            .copy_text(model::summary_markdown(Task::Compare, &all, ""));
                        host.status("summary copied");
                    }
                });
            }
        }
    }

    // -- Import a definition ------------------------------------------------------

    fn import_ui(&mut self, ui: &mut Ui, t: &Tokens, host: &mut Host<'_>, cur: usize) {
        let m = &mut self.imp;
        match cur {
            0 => {
                dim(
                    ui,
                    t,
                    "A TunerPro XDF or an ASAM A2L describing your software's maps.",
                );
                ui.horizontal(|ui| {
                    if theme::button(ui, t, Some(icons::FILE_PLUS), "Choose file…").clicked() {
                        if let Some(p) = host.pick_file(
                            "Definition file",
                            &[("XDF / A2L", &["xdf", "XDF", "a2l", "A2L"]), ALL_FILTER],
                        ) {
                            m.path = Some(p);
                            m.steps.reset_from(0);
                        }
                    }
                    match &m.path {
                        Some(p) => ui.label(RichText::new(file_name(p)).color(t.fg)),
                        None => ui.label(RichText::new("no file chosen").color(t.fg_faint)),
                    };
                });
                ui.add_space(6.0);
                dim(
                    ui,
                    t,
                    "A2L only, optional: the CPU address where the flash starts (hex). It is \
                     subtracted from every address so the maps point into the dump.",
                );
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut m.base)
                            .hint_text("e.g. 80000000")
                            .desired_width(160.0),
                    )
                    .changed()
                {
                    m.steps.reset_from(0);
                }
                ui.add_space(8.0);
                if run_button(ui, t, m.path.is_some() && m.job.is_none(), "Read it") {
                    m.start(host);
                }
                job_line(ui, t, m.job.as_ref());
                error_line(ui, t, m.error.as_deref());
            }
            1 => {
                let Some(imp) = &m.imp else { return };
                findings_ui(ui, t, &model::preview_findings(imp));
                if !imp.warnings.is_empty() {
                    egui::CollapsingHeader::new(format!("Import notes ({})", imp.warnings.len()))
                        .id_salt("imp-notes")
                        .show(ui, |ui| {
                            for w in &imp.warnings {
                                faint(ui, t, w);
                            }
                        });
                }
                ui.add_space(6.0);
                egui::Grid::new("imp-maps")
                    .num_columns(3)
                    .spacing(Vec2::new(14.0, 3.0))
                    .show(ui, |ui| {
                        for h in ["Map", "Size", "Address"] {
                            ui.label(RichText::new(h).small().color(t.fg_faint));
                        }
                        ui.end_row();
                        for mp in imp.maps.iter().take(MAX_PREVIEW) {
                            ui.label(RichText::new(&mp.name).color(t.fg));
                            ui.label(mono(format!("{} × {}", mp.cols, mp.rows), t));
                            ui.label(mono(format!("0x{:08X}", mp.address), t));
                            ui.end_row();
                        }
                    });
                if imp.maps.len() > MAX_PREVIEW {
                    faint(
                        ui,
                        t,
                        &format!("… and {} more", imp.maps.len() - MAX_PREVIEW),
                    );
                }
                if !imp.maps.is_empty() {
                    next_button(ui, t, &mut m.steps, Task::Import);
                }
            }
            2 => {
                let Some(imp) = &m.imp else { return };
                let name = host
                    .image_path()
                    .map(file_name)
                    .unwrap_or_else(|| "the opened dump".into());
                let fit = model::fit_findings(imp, host.image().map(<[u8]>::len), m.based, &name);
                findings_ui(ui, t, &fit);
                if host.image().is_none()
                    && theme::button(ui, t, Some(icons::FOLDER_OPEN), "Open a dump…").clicked()
                {
                    if let Some(p) =
                        host.pick_file("Dump to check against", &[IMAGE_FILTER, ALL_FILTER])
                    {
                        host.act(HostAction::OpenImage(p));
                        host.status("dump opened in the Flash view: come back to Guided tasks");
                    }
                }
                next_button(ui, t, &mut m.steps, Task::Import);
            }
            _ => {
                let Some(imp) = &m.imp else { return };
                let mut all = model::preview_findings(imp);
                all.extend(model::fit_findings(
                    imp,
                    host.image().map(<[u8]>::len),
                    m.based,
                    "the opened dump",
                ));
                verdict_ui(ui, t, Task::Import, &all);
                faint(
                    ui,
                    t,
                    "The definition is added for this session only: nothing is written to \
                     disk. Saving a project keeps its maps.",
                );
                ui.add_space(8.0);
                let added = m.added.clone();
                ui.horizontal_wrapped(|ui| match added {
                    None => {
                        if theme::primary_button(
                            ui,
                            t,
                            Some(icons::FILE_PLUS),
                            "Add to this session",
                        )
                        .clicked()
                        {
                            m.add(host);
                        }
                    }
                    Some(id) => {
                        theme::pill(ui, t, "Added", Tone::Ok, false);
                        ui.label(RichText::new(id).color(t.fg_dim));
                        if theme::button(ui, t, Some(icons::ARROW_RIGHT), "Open in Maps").clicked()
                        {
                            host.act(HostAction::ShowView("maps".into()));
                        }
                    }
                });
            }
        }
    }
}

/// Show map `idx` of the compared definition on the tuned image in the Flash
/// view (the tuned file is opened when it is not the opened dump).
fn show_tuned_map(host: &mut Host<'_>, out: &Outcome, idx: usize) {
    let Some(def) = &out.def else { return };
    if let Side::File(p) = &out.tuned_side {
        if host.image_path() != Some(p.as_path()) {
            if host.image_edited() {
                host.status("the opened dump has unsaved edits: save it in the Flash view first");
                return;
            }
            host.act(HostAction::OpenImage(p.clone()));
        }
    }
    host.act(HostAction::SelectDefinition(def.id.clone()));
    host.act(HostAction::SelectMap(idx));
    host.act(HostAction::ShowView("flash".into()));
}

// ---------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------

fn card<R>(ui: &mut Ui, t: &Tokens, body: impl FnOnce(&mut Ui) -> R) -> R {
    theme::panel_frame(t)
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            body(ui)
        })
        .inner
}

fn dim(ui: &mut Ui, t: &Tokens, s: &str) {
    ui.add(egui::Label::new(RichText::new(s).color(t.fg_dim)).wrap());
}

fn faint(ui: &mut Ui, t: &Tokens, s: &str) {
    ui.add(egui::Label::new(RichText::new(s).small().color(t.fg_faint)).wrap());
}

fn mono(s: impl Into<String>, t: &Tokens) -> RichText {
    RichText::new(s.into())
        .font(font(MONO_MEDIUM, 12.0))
        .color(t.fg)
}

fn kv_grid(ui: &mut Ui, t: &Tokens, id: &str, rows: &[(String, String)]) {
    egui::Grid::new(id)
        .num_columns(2)
        .spacing(Vec2::new(18.0, 4.0))
        .show(ui, |ui| {
            for (k, v) in rows {
                ui.label(RichText::new(k).color(t.fg_dim));
                ui.add(egui::Label::new(RichText::new(v).color(t.fg)).wrap());
                ui.end_row();
            }
        });
}

fn family_text(r: &Report) -> String {
    let mut s = match &r.variant {
        Some(v) if !r.family.contains(v.as_str()) => format!("{} {v}", r.family),
        _ => r.family.clone(),
    };
    if let Some(c) = r.family_confidence {
        s.push_str(&format!(" ({c} confidence)"));
    }
    s
}

fn side_text(s: &SideFacts) -> String {
    let mut v = format!("{}: {}, {} bytes", s.name, s.family, s.size);
    if let Some(sw) = &s.sw {
        v.push_str(&format!(", software {sw}"));
    }
    v
}

/// The opened dump or a file, as one choice.
fn source_picker(
    ui: &mut Ui,
    t: &Tokens,
    host: &Host<'_>,
    salt: &str,
    title: &str,
    side: &mut Option<Side>,
) {
    ui.push_id(salt, |ui| {
        ui.horizontal_wrapped(|ui| {
            let opened = host.image().is_some();
            let label = match host.image_path() {
                Some(p) if opened => format!("Opened dump ({})", file_name(p)),
                _ if opened => "Opened dump".into(),
                _ => "Opened dump (none open)".into(),
            };
            ui.add_enabled_ui(opened, |ui| {
                if ui
                    .selectable_label(*side == Some(Side::Opened), label)
                    .clicked()
                {
                    *side = Some(Side::Opened);
                }
            });
            if theme::button(ui, t, Some(icons::FILE), "File…").clicked() {
                if let Some(p) = host.pick_file(title, &[IMAGE_FILTER, ALL_FILTER]) {
                    *side = Some(Side::File(p));
                }
            }
            if let Some(Side::File(p)) = side {
                ui.label(RichText::new(file_name(p)).color(t.fg));
            }
        });
    });
}

fn run_button(ui: &mut Ui, t: &Tokens, enabled: bool, label: &str) -> bool {
    ui.add_enabled_ui(enabled, |ui| {
        theme::primary_button(ui, t, Some(icons::ARROW_RIGHT), label)
    })
    .inner
    .clicked()
}

fn next_button(ui: &mut Ui, t: &Tokens, steps: &mut Steps, task: Task) {
    ui.add_space(8.0);
    if theme::primary_button(ui, t, Some(icons::ARROW_RIGHT), "Next").clicked() {
        steps.advance(task.steps().len());
    }
}

fn job_line<T>(ui: &mut Ui, t: &Tokens, job: Option<&JobHandle<T>>) {
    if let Some(j) = job {
        let (frac, msg) = j.progress();
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new());
            ui.label(RichText::new(format!("{msg} ({:.0}%)", frac * 100.0)).color(t.fg_dim));
        });
    }
}

fn error_line(ui: &mut Ui, t: &Tokens, e: Option<&str>) {
    if let Some(e) = e {
        ui.add(egui::Label::new(RichText::new(e).color(t.crit)).wrap());
    }
}

fn step_bar(ui: &mut Ui, t: &Tokens, task: Task, steps: &mut Steps, busy: bool) {
    let mut go = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
        for (i, name) in task.steps().iter().enumerate() {
            let col = if i == steps.current {
                t.accent
            } else if i < steps.done {
                t.ok
            } else {
                t.fg_faint
            };
            let text = RichText::new(format!("{}  {name}", i + 1)).color(col);
            let ok = steps.reachable(i) && !busy;
            if ui
                .add_enabled(ok, egui::Button::selectable(i == steps.current, text))
                .clicked()
            {
                go = Some(i);
            }
        }
    });
    if let Some(i) = go {
        steps.go_to(i);
    }
}

fn finding_ui(ui: &mut Ui, t: &Tokens, x: &Finding) {
    ui.horizontal_wrapped(|ui| {
        theme::pill(ui, t, x.level.word(), tone(x.level), false);
        ui.label(
            RichText::new(&x.title)
                .font(font(UI_STRONG, 13.0))
                .color(t.fg),
        );
    });
    ui.add(egui::Label::new(RichText::new(&x.text).color(t.fg_dim)).wrap());
    ui.add_space(4.0);
}

fn findings_ui(ui: &mut Ui, t: &Tokens, items: &[Finding]) {
    for x in items {
        finding_ui(ui, t, x);
    }
}

fn verdict_ui(ui: &mut Ui, t: &Tokens, task: Task, all: &[Finding]) {
    let w = model::worst(all);
    ui.horizontal_wrapped(|ui| {
        theme::pill(ui, t, w.word(), tone(w), false);
        ui.label(
            RichText::new(model::headline(task, w))
                .font(font(UI_STRONG, 14.0))
                .color(t.fg),
        );
    });
    ui.add_space(6.0);
    findings_ui(ui, t, all);
}
