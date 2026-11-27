//! The guided tasks' wording on SYNTHETIC facts: the step bar, the
//! precheck and compare findings, the verdict headline and the summary, and
//! the import fit check. The native app keeps the tests that build the facts
//! from its own engines (Analyze bin, Compare, the Maps import) and the flows
//! through its host frame.

use super::*;
use opentune_core::ecudef::MapDef;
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

fn maps(addresses: &[u32]) -> Vec<MapDef> {
    addresses
        .iter()
        .map(|&a| MapDef {
            name: format!("m{a:X}"),
            address: a,
            rows: 1,
            cols: 4,
            ..Default::default()
        })
        .collect()
}

fn imported<'a>(maps: &'a [MapDef], kind: &'a str) -> ImportFacts<'a> {
    ImportFacts {
        kind,
        title: "Demo",
        maps,
        warnings: 0,
    }
}

#[test]
fn fit_check_rates_against_the_open_dump() {
    let m = maps(&[0x0, 0x10]);
    let imp = imported(&m, "xdf");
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
    let hi = maps(&[0x8000_0000, 0x8000_0010]);
    let a2l = imported(&hi, "a2l");
    let none = fit_findings(&a2l, Some(0x100), false, "d");
    assert_eq!(levels(&none), vec![Level::Bad]);
    assert!(none[0].text.contains("CPU base"), "{}", none[0].text);
    let based = fit_findings(&a2l, Some(0x100), true, "d");
    assert!(!based[0].text.contains("CPU base"));
    assert_eq!(fit_count(&m, 0x12), (1, 2));
    assert_eq!(
        levels(&preview_findings(&imported(&[], "xdf"))),
        vec![Level::Bad]
    );
    let noted = ImportFacts {
        warnings: 2,
        ..imported(&m, "xdf")
    };
    let v = preview_findings(&noted);
    assert_eq!(levels(&v), vec![Level::Ok, Level::Info]);
    assert_eq!(v[0].text, "XDF file \u{201c}Demo\u{201d}.");
    assert_eq!(v[1].title, "2 import note(s)");
}

#[test]
fn data_len_counts_cells_times_width_with_a_floor_of_one() {
    let m = MapDef {
        rows: 0,
        cols: 0,
        ..Default::default()
    };
    assert_eq!(data_len(&m), m.data_type.byte_len() as u64);
    let m = MapDef {
        rows: 3,
        cols: 4,
        ..Default::default()
    };
    assert_eq!(data_len(&m), 12 * m.data_type.byte_len() as u64);
}

#[test]
fn changed_maps_sort_by_cells_then_index() {
    let c = |idx, cells| Changed {
        idx,
        name: format!("m{idx}"),
        cells,
        d_max: 0.0,
        unit: String::new(),
    };
    let mut x = CompareFacts {
        changed: vec![c(3, 1), c(2, 5), c(1, 5)],
        ..Default::default()
    };
    x.sort_changed();
    let order: Vec<usize> = x.changed.iter().map(|c| c.idx).collect();
    assert_eq!(order, vec![1, 2, 3]);
}
