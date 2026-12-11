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

fn facts() -> PrecheckFacts {
    PrecheckFacts {
        size: 0x8_0000,
        family: "EDC16".into(),
        confidence: Some("high".into()),
        ids: vec!["1037351289".into(), "0281010123".into()],
        part: Some("0281010123".into()),
        def: Some("Synthetic EDC16".into()),
        checksum: Some(ChecksumFacts {
            algo: "edc16".into(),
            ok: 3,
            total: 3,
            recognised: true,
            error: None,
        }),
        ..Default::default()
    }
}

// ---------------------------------------------------------------------------
// Model
// ---------------------------------------------------------------------------

#[test]
fn steps_advance_reach_and_go_stale() {
    let mut s = Steps::default();
    assert!(s.reachable(0) && !s.reachable(1));
    s.go_to(2);
    assert_eq!(s.current, 0, "an unreached step cannot be opened");
    s.advance(4);
    s.advance(4);
    assert_eq!((s.current, s.done), (2, 2));
    s.go_to(0);
    assert_eq!((s.current, s.done), (0, 2), "going back keeps progress");
    s.go_to(2);
    s.advance(4);
    s.advance(4);
    assert_eq!((s.current, s.done), (3, 3), "the last step is the ceiling");
    s.reset_from(1);
    assert_eq!((s.current, s.done), (1, 1));
    for t in Task::ALL {
        assert_eq!(t.steps().len(), 4, "{}", t.title());
    }
}

#[test]
fn a_clean_recognised_file_has_no_problem() {
    let all = precheck_findings(&facts(), "");
    assert!(worst(&all) <= Level::Info, "{all:?}");
    assert_eq!(
        headline(Task::Precheck, worst(&all)),
        "No problems found by these checks."
    );
    assert!(all
        .iter()
        .any(|x| x.title == "All 3 checksum blocks match (edc16)"));
}

#[test]
fn the_label_number_is_matched_loosely_and_a_mismatch_is_a_problem() {
    let ok = identify_findings(&facts(), "0 281 010-123");
    assert!(ok
        .iter()
        .any(|x| x.level == Level::Ok && x.title.starts_with("Matches")));
    let bad = identify_findings(&facts(), "0281999999");
    assert!(bad
        .iter()
        .any(|x| x.level == Level::Bad && x.title.starts_with("Does not match")));
    let none = PrecheckFacts {
        ids: vec![],
        part: None,
        ..facts()
    };
    let v = identify_findings(&none, "0281010123");
    assert!(v.iter().any(|x| x.title.starts_with("Cannot compare")));
    assert_eq!(norm_id(" 0281-010.123 "), "0281010123");
}

#[test]
fn an_unknown_or_uncertain_family_asks_for_a_check() {
    let unknown = PrecheckFacts {
        family: "Unknown".into(),
        checksum: None,
        ..facts()
    };
    let v = identify_findings(&unknown, "");
    assert_eq!(v[0].title, "ECU family not recognised");
    assert_eq!(v[0].level, Level::Warn);
    let contested = PrecheckFacts {
        contested: true,
        ..facts()
    };
    assert_eq!(identify_findings(&contested, "")[0].level, Level::Warn);
    let low = PrecheckFacts {
        confidence: Some("low".into()),
        ..facts()
    };
    assert!(identify_findings(&low, "")[0]
        .title
        .contains("low confidence"));
    let empty = PrecheckFacts::default();
    assert_eq!(levels(&identify_findings(&empty, "")), vec![Level::Bad]);
}

#[test]
fn checksum_outcomes_are_rated_without_guessing() {
    let with = |c: Option<ChecksumFacts>, edited: bool| {
        checksum_findings(&PrecheckFacts {
            checksum: c,
            edited,
            ..facts()
        })
    };
    let ck = |ok, total, recognised, error: Option<&str>| {
        Some(ChecksumFacts {
            algo: "edc16".into(),
            ok,
            total,
            recognised,
            error: error.map(str::to_string),
        })
    };
    assert_eq!(levels(&with(None, false)), vec![Level::Warn]);
    assert_eq!(levels(&with(ck(3, 3, true, None), false)), vec![Level::Ok]);
    let consistent = with(ck(3, 3, false, None), false);
    assert_eq!(levels(&consistent), vec![Level::Warn]);
    assert!(consistent[0].text.contains("unconfirmed"));
    let bad = with(ck(1, 3, true, None), false);
    assert_eq!(levels(&bad), vec![Level::Bad]);
    assert_eq!(bad[0].title, "2 of 3 checksum blocks do not match (edc16)");
    let refused = with(ck(0, 0, false, Some("no blocks located")), false);
    assert_eq!(levels(&refused), vec![Level::Warn]);
    assert!(refused[0].text.contains("no blocks located"));
    assert_eq!(
        levels(&with(ck(0, 0, true, None), false)),
        vec![Level::Warn]
    );
    assert_eq!(
        levels(&with(ck(3, 3, true, None), true)),
        vec![Level::Ok, Level::Info],
        "unsaved edits are noted"
    );
    let all = with(ck(1, 3, true, None), false);
    assert_eq!(
        headline(Task::Precheck, worst(&all)),
        "Not ready to flash: fix the problems below first."
    );
}

#[test]
fn the_summary_carries_the_headline_every_finding_and_the_footer() {
    let all = precheck_findings(&facts(), "0281999999");
    let md = summary_markdown(Task::Precheck, &all, PRECHECK_DISCLAIMER);
    assert!(md.starts_with("# Check a .bin before you flash\n"));
    assert!(md.contains("**Not ready to flash"));
    assert!(md.contains("- **Problem: Does not match 0281999999**"));
    assert!(md.trim_end().ends_with(PRECHECK_DISCLAIMER));
    assert_eq!(md.matches("\n- **").count(), all.len());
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

#[test]
fn pairs_of_different_size_or_software_are_flagged() {
    let a = side("stock.bin", 1024, Some("1037351289"));
    let v = pair_findings(&a, &side("tuned.bin", 2048, Some("1037351289")));
    assert_eq!(v[0].title, "Different sizes");
    assert_eq!(v[0].level, Level::Bad);
    let v = pair_findings(&a, &side("tuned.bin", 1024, Some("1037999999")));
    assert_eq!(levels(&v), vec![Level::Warn]);
    let v = pair_findings(&a, &side("tuned.bin", 1024, Some("1037 351289")));
    assert_eq!(
        levels(&v),
        vec![Level::Ok],
        "same software, written differently"
    );
    let mut other = side("tuned.bin", 1024, None);
    other.family = "ME7".into();
    assert_eq!(pair_findings(&a, &other)[0].title, "Different ECU families");
}

fn cmp_facts() -> CompareFacts {
    CompareFacts {
        stock: side("stock.bin", 1000, Some("1")),
        tuned: side("tuned.bin", 1000, Some("1")),
        diff_bytes: 20,
        regions: 3,
        outside: 1,
        def: Some("Synthetic".into()),
        maps_total: 10,
        changed: vec![Changed {
            idx: 4,
            name: "Boost".into(),
            cells: 12,
            d_max: 150.0,
            unit: "hPa".into(),
        }],
    }
}

#[test]
fn compare_findings_say_what_changed_and_where() {
    let v = compare_findings(&cmp_facts());
    let titles: Vec<&str> = v.iter().map(|x| x.title.as_str()).collect();
    assert!(titles.contains(&"1 of 10 maps changed"), "{titles:?}");
    assert!(titles.contains(&"1 changed region(s) outside the known maps"));
    assert!(v.iter().any(|x| x.text.contains("Boost (12 cells)")));
    assert!(worst(&v) <= Level::Info);

    let same = CompareFacts {
        diff_bytes: 0,
        ..cmp_facts()
    };
    assert_eq!(
        compare_findings(&same).last().unwrap().title,
        "The files are identical"
    );

    let big = CompareFacts {
        diff_bytes: 400,
        ..cmp_facts()
    };
    assert!(compare_findings(&big)
        .iter()
        .any(|x| x.level == Level::Warn && x.title == "A large part of the file differs"));

    let nodef = CompareFacts {
        def: None,
        changed: vec![],
        ..cmp_facts()
    };
    let v = compare_findings(&nodef);
    assert!(v.iter().any(|x| x.title == "No definition chosen"));
    assert!(!v.iter().any(|x| x.title.contains("outside the known maps")));

    let mut badck = cmp_facts();
    badck.tuned.checksum = Some((1, 3));
    assert!(compare_findings(&badck)
        .iter()
        .any(|x| x.title == "The tuned file's checksums do not match"));
}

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
    let x = CompareFacts::new(side("a", 64, None), side("b", 64, None), &out);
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
    let x = PrecheckFacts::from_report(&r, false);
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
