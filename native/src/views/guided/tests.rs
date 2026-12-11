//! Guided tasks: the wording (model) and the flows through a real host
//! frame (jobs, actions). Nothing here may write a file or reach an adapter:
//! the rig has none, and every flow asserts the actions it asked for.

use super::model::*;
use super::*;
use crate::views::analyze::tests::Rig;
use crate::views::compare::diff::tests::syn_def;
use opentune_core::ecudef::MapDef;

fn tmp_file(tag: &str, ext: &str, data: &[u8]) -> PathBuf {
    let p = std::env::temp_dir().join(format!(
        "ot-native-guided-{tag}-{}.{ext}",
        std::process::id()
    ));
    std::fs::write(&p, data).unwrap();
    p
}

fn levels(v: &[Finding]) -> Vec<Level> {
    v.iter().map(|x| x.level).collect()
}

fn side(name: &str, size: usize, sw: Option<&str>) -> SideFacts {
    SideFacts {
        name: name.into(),
        size,
        family: "EDC16".into(),
        sw: sw.map(str::to_string),
        checksum: Some((3, 3)),
    }
}

// ---------------------------------------------------------------------------
// Facts from the app's engines (the wording itself is tested in
// `opentune_wizard::guided`)
// ---------------------------------------------------------------------------

#[test]
fn compare_facts_come_from_the_real_diff() {
    let def = syn_def();
    let a = vec![0u8; 64];
    let mut b = a.clone();
    b[0] = 9; // the 2x2 "grid" map
    b[1] = 9;
    b[40] = 1; // no map there
    let out = diff::run(
        ("a".into(), Side::Opened, a),
        ("b".into(), Side::Opened, b),
        Some(def),
        GAP,
        1,
    );
    let x = compare_facts(side("a", 64, None), side("b", 64, None), &out);
    assert_eq!(x.diff_bytes, 3);
    assert_eq!(x.maps_total, 3);
    assert_eq!(x.changed.len(), 1);
    assert_eq!(
        (x.changed[0].name.as_str(), x.changed[0].cells),
        ("grid", 2)
    );
    assert_eq!(x.outside, 1, "the byte at 40 lies in no map");
}

fn imported(addresses: &[u32], kind: &'static str) -> Imported {
    Imported {
        kind,
        title: "Demo".into(),
        maps: addresses
            .iter()
            .map(|&a| MapDef {
                name: format!("m{a:X}"),
                address: a,
                rows: 1,
                cols: 4,
                ..Default::default()
            })
            .collect(),
        warnings: vec![],
    }
}

#[test]
fn fit_check_rates_against_the_open_dump() {
    let imp = imported(&[0x0, 0x10], "xdf");
    assert_eq!(
        levels(&fit_findings(&imp, None, false, "d")),
        vec![Level::Info]
    );
    assert_eq!(
        levels(&fit_findings(&imp, Some(0x100), false, "d")),
        vec![Level::Ok]
    );
    let some = fit_findings(&imp, Some(0x12), false, "d");
    assert_eq!(levels(&some), vec![Level::Warn]);
    assert_eq!(some[0].title, "1 of 2 maps do not fit inside d");
    let a2l = imported(&[0x8000_0000, 0x8000_0010], "a2l");
    let none = fit_findings(&a2l, Some(0x100), false, "d");
    assert_eq!(levels(&none), vec![Level::Bad]);
    assert!(none[0].text.contains("CPU base"), "{}", none[0].text);
    let based = fit_findings(&a2l, Some(0x100), true, "d");
    assert!(!based[0].text.contains("CPU base"));
    assert_eq!(fit_count(&imp.maps, 0x12), (1, 2));
    assert_eq!(
        levels(&preview_findings(&imported(&[], "xdf"))),
        vec![Level::Bad]
    );
}

#[test]
fn facts_from_a_real_analysis_of_a_synthetic_image() {
    let bytes = opentune_diag::scan::synth::build(opentune_diag::scan::synth::SynthFamily::Me7);
    let r = report::analyze(&report::Input {
        name: "synthetic.bin".into(),
        file: None,
        bytes,
        defs: vec![],
        catalog: Catalog::default(),
        resolvers: vec![],
        algo: None,
    });
    let x = precheck_facts(&r, false);
    assert!(x.recognised());
    assert_eq!(x.family, "ME7");
    assert!(x.ids.iter().any(|v| v == "0261209999"));
    assert_eq!(x.checksum.as_ref().map(|c| c.algo.as_str()), Some("me7"));
    let v = identify_findings(&x, "0261 209 999");
    assert!(v.iter().any(|f| f.title.starts_with("Matches")), "{v:?}");
}

// ---------------------------------------------------------------------------
// Flows through a host frame
// ---------------------------------------------------------------------------

#[test]
fn precheck_of_the_opened_dump_runs_in_a_job_and_asks_nothing() {
    let img = opentune_diag::scan::synth::build(opentune_diag::scan::synth::SynthFamily::Me7);
    let mut rig = Rig::new(Some(img), Vec::new());
    let mut v = GuidedView {
        task: Some(Task::Precheck),
        ..Default::default()
    };
    v.pre.catalog = Some(Catalog::default());
    rig.frame(&mut v);
    v.pre.src = Some(Side::Opened);
    rig.with_host(|h| v.pre.start(h));
    assert!(v.pre.job.is_some());
    rig.until(&mut v, |v| v.pre.job.is_none());
    assert!(v.pre.error.is_none(), "{:?}", v.pre.error);
    assert_eq!(v.pre.steps.current, 1, "on to Identify");
    assert_eq!(v.pre.report.as_ref().unwrap().family, "ME7");
    // Every step renders.
    for i in 0..4 {
        v.pre.steps.done = 3;
        v.pre.steps.go_to(i);
        rig.frame(&mut v);
    }
    assert!(rig.actions.is_empty(), "rendering asks nothing of the app");
}

#[test]
fn compare_flow_identifies_compares_and_opens_the_tuned_map() {
    let def = syn_def();
    let stock = vec![0u8; 64];
    let mut tuned = stock.clone();
    tuned[0] = 4;
    let tuned_path = tmp_file("tuned", "bin", &tuned);
    let mut rig = Rig::new(Some(stock), vec![def.clone()]);
    let mut v = GuidedView {
        task: Some(Task::Compare),
        ..Default::default()
    };
    v.cmp.stock = Some(Side::Opened);
    v.cmp.tuned = Some(Side::File(tuned_path.clone()));
    rig.with_host(|h| v.cmp.identify(h));
    rig.until(&mut v, |v| v.cmp.prep.is_none());
    assert!(v.cmp.error.is_none(), "{:?}", v.cmp.error);
    assert_eq!(v.cmp.steps.current, 1);
    let pair = v.cmp.pair.as_ref().unwrap();
    assert_eq!((pair.sf.size, pair.tf.size), (64, 64));
    v.cmp.def_id = Some(def.id.clone());
    rig.with_host(|h| v.cmp.compare(h));
    rig.until(&mut v, |v| v.cmp.job.is_none());
    assert_eq!(v.cmp.steps.current, 2);
    let x = v.cmp.facts.as_ref().unwrap();
    assert_eq!((x.diff_bytes, x.changed.len()), (1, 1));
    rig.frame(&mut v);
    v.cmp.steps.advance(4);
    rig.frame(&mut v);
    assert!(rig.actions.is_empty());
    let out = v.cmp.out.clone().unwrap();
    rig.with_host(|h| show_tuned_map(h, &out, 0));
    assert_eq!(
        rig.actions,
        vec![
            HostAction::OpenImage(tuned_path.clone()),
            HostAction::SelectDefinition(def.id.clone()),
            HostAction::SelectMap(0),
            HostAction::ShowView("flash".into()),
        ]
    );
    let _ = std::fs::remove_file(tuned_path);
}

const XDF: &str = r#"<XDFFORMAT version="1.60"><XDFHEADER><deftitle>Demo XDF</deftitle></XDFHEADER>
<XDFTABLE><title>AFR</title><XDFAXIS id="z">
<EMBEDDEDDATA mmedaddress="0x10" mmedelementsizebits="8"/>
<MATH equation="X/128"><VAR id="X"/></MATH>
</XDFAXIS></XDFTABLE></XDFFORMAT>"#;

#[test]
fn import_flow_previews_checks_the_fit_and_adds_for_the_session_only() {
    let path = tmp_file("demo", "xdf", XDF.as_bytes());
    let mut rig = Rig::new(Some(vec![0u8; 0x20]), Vec::new());
    let mut v = GuidedView {
        task: Some(Task::Import),
        ..Default::default()
    };
    v.imp.base = "zz".into();
    v.imp.path = Some(path.clone());
    rig.with_host(|h| v.imp.start(h));
    assert!(
        v.imp.error.is_some() && v.imp.job.is_none(),
        "a bad base is refused"
    );
    v.imp.base.clear();
    rig.with_host(|h| v.imp.start(h));
    rig.until(&mut v, |v| v.imp.job.is_none());
    assert!(v.imp.error.is_none(), "{:?}", v.imp.error);
    assert_eq!(v.imp.steps.current, 1);
    let imp = v.imp.imp.as_ref().unwrap();
    assert_eq!(imp.maps.len(), 1);
    assert_eq!(
        levels(&fit_findings(imp, Some(0x20), false, "d")),
        vec![Level::Ok]
    );
    for _ in 0..2 {
        v.imp.steps.advance(4);
        rig.frame(&mut v);
    }
    assert!(
        rig.actions.is_empty(),
        "nothing is added before the user asks"
    );
    rig.with_host(|h| v.imp.add(h));
    let id = v.imp.added.clone().unwrap();
    assert!(id.starts_with("session-xdf-"), "{id}");
    assert!(matches!(
        &rig.actions[..],
        [HostAction::AddDefinition(d), HostAction::SelectDefinition(s)]
            if d.id == id && *s == id && d.maps.len() == 1
    ));
    // The XDF file is untouched.
    assert_eq!(std::fs::read(&path).unwrap(), XDF.as_bytes());
    let _ = std::fs::remove_file(path);
}

#[test]
fn the_picker_renders_without_asking_anything() {
    let mut rig = Rig::new(None, Vec::new());
    let mut v = GuidedView::default();
    rig.frame(&mut v);
    assert!(v.task.is_none());
    assert!(rig.actions.is_empty());
    assert_eq!(v.id(), "guided");
    assert_eq!(v.group(), ViewGroup::Calibration);
}

#[test]
fn guided_tasks_are_public_and_registered_on_stable() {
    assert_eq!(TIER, Tier::Public);
    let stable = crate::host::BuildChannel::new("stable");
    assert!(crate::views::builtin::views(&stable)
        .iter()
        .any(|v| v.id() == "guided"));
}
