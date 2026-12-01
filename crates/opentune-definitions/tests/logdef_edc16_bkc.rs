//! The shipped engine measuring-block logger definition
//! (`enginedefs/vag-edc16-bkc.logger.json`) loads as an OpenTune `LogDef` and
//! validates with no structural errors, exposing the labelled BKC channels as
//! named live parameters.
use opentune_definitions::logdef::load;
use std::path::Path;

#[test]
fn bkc_logger_loads_and_validates() {
    let p = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../enginedefs/vag-edc16-bkc.logger.json");
    let text = std::fs::read_to_string(&p).expect("read logger def");
    let def = load(&text).expect("parse logger def");
    let errs = def.validate();
    assert!(errs.is_empty(), "logger def must validate: {errs:?}");
    // One protocol group, many named channels.
    assert_eq!(def.protocols.len(), 1);
    assert!(def.param_count() >= 70, "got {}", def.param_count());
    // The labelled channels are present and named.
    let (_, _, rpm) = def
        .params()
        .find(|(_, _, p)| p.id == "g01c0")
        .expect("group 1 cell 0 parameter");
    assert!(rpm.name.contains("Engine speed"), "{}", rpm.name);
    assert_eq!(rpm.units, "rpm");
    let (_, _, fuel) = def
        .params()
        .find(|(_, _, p)| p.id == "g15c2")
        .expect("group 15 cell 2 parameter");
    assert_eq!(fuel.units, "L/h");
}
