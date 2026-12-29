//! End-to-end CLI tests for the two new offline read paths, driven against the
//! virtual car (`--driver vcar`) so no hardware is touched:
//!
//! * `opentune autoscan --json` / `--verbose` — the full scan result as JSON
//!   (codes, status, descriptions, identity DIDs) and the per-DTC text mode.
//! * `opentune uds read-did <DID>…` — the generic UDS ReadDataByIdentifier
//!   reader (raw bytes + ASCII, text and JSON).
use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn cli(args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_opentune"))
        .current_dir(root())
        .args(args)
        .output()
        .expect("run opentune");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr),
    )
}

const DEMO_VIN: &str = "TESTVCAR0D0000001";
const MODULES: &str = "packs/vcar-demo/modules/vcar-demo.json";

// ---------------------------------------------------------------------------
// autoscan --json / --verbose
// ---------------------------------------------------------------------------

#[test]
fn autoscan_json_carries_codes_status_and_identity() {
    let (ok, out) = cli(&[
        "autoscan",
        "--modules",
        MODULES,
        "--driver",
        "vcar",
        "--json",
    ]);
    assert!(ok, "{out}");
    // Pure JSON on stdout: it parses as the VehicleScan shape.
    let v: serde_json::Value = serde_json::from_str(out.trim()).expect("autoscan --json is JSON");
    let modules = v["modules"].as_array().expect("modules array");
    assert_eq!(modules.len(), 8, "every module in the map is reported");

    // The engine is present, carries the VIN, and its identity DIDs are in the
    // JSON (not just a count).
    let engine = modules
        .iter()
        .find(|m| m["name"] == "Engine")
        .expect("Engine module");
    assert_eq!(engine["present"], true);
    assert_eq!(engine["identity"]["vin"], DEMO_VIN);
    let dids = engine["identity"]["dids"]
        .as_array()
        .expect("identity dids");
    assert!(
        dids.iter().any(|d| d["did"] == 0xF187),
        "part-number DID present"
    );

    // DTCs come through with code, status byte and a decoded description.
    let dtcs = engine["dtcs"].as_array().expect("engine dtcs");
    assert!(!dtcs.is_empty(), "engine has stored codes");
    let first = &dtcs[0];
    assert!(
        first["code"].as_str().unwrap().len() == 5,
        "5-char DTC code"
    );
    assert!(first["status"].is_number(), "UDS status byte present");
    assert!(
        !first["description"].as_str().unwrap().is_empty(),
        "decoded description present"
    );

    // The not-fitted module is reported absent, not dropped.
    assert!(modules
        .iter()
        .any(|m| m["name"].as_str().unwrap().starts_with("Parking") && m["present"] == false));
}

#[test]
fn autoscan_verbose_lists_each_code() {
    let (ok, out) = cli(&[
        "autoscan",
        "--modules",
        MODULES,
        "--driver",
        "vcar",
        "--verbose",
    ]);
    assert!(ok, "{out}");
    // The summary header is still there.
    assert!(out.contains("present"), "{out}");
    // Verbose lists the VIN DID value and individual DTC codes (P0101 is seeded
    // on the engine in the demo profile).
    assert!(out.contains(DEMO_VIN), "identity DID value listed:\n{out}");
    assert!(out.contains("P0101"), "a DTC code is listed:\n{out}");
}

#[test]
fn autoscan_text_default_is_unchanged() {
    let (ok, out) = cli(&["autoscan", "--modules", MODULES, "--driver", "vcar"]);
    assert!(ok, "{out}");
    assert!(out.contains("Scanned 8 modules"), "{out}");
    // Plain text mode does not dump the JSON braces or per-code lines.
    assert!(!out.contains("\"modules\""), "{out}");
}

/// The adapter link comes from flags, which win over the environment.
#[test]
fn autoscan_takes_the_connection_flags() {
    let run = |args: &[&str], port_env: &str| {
        let mut all = vec!["autoscan", "--modules", MODULES, "--driver", "vcar"];
        all.extend_from_slice(args);
        let out = Command::new(env!("CARGO_BIN_EXE_opentune"))
            .current_dir(root())
            .args(&all)
            .env("OPENTUNE_PORT", port_env)
            .output()
            .expect("run opentune");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned()
                + &String::from_utf8_lossy(&out.stderr),
        )
    };
    // For vcar the port is the profile: a bad one makes every open fail.
    let (_, out) = run(&[], "/nonexistent/profile.json");
    assert!(out.contains("0 present"), "{out}");
    let (ok, out) = run(&["--port", "demo"], "/nonexistent/profile.json");
    assert!(ok && !out.contains(" 0 present"), "{out}");
    // Bad flags are refused before the scan starts.
    for (args, want) in [
        (&["--baud", "fast"][..], "--baud"),
        (&["--opt", "novalue"], "KEY=VALUE"),
        (&["--opt", "port=x"], "--port"),
        (&["--opt", "transport=tp20"], "module map"),
        (&["--opt", "a=1", "--opt", "a=2"], "more than once"),
    ] {
        let (ok, out) = run(args, "");
        assert!(!ok && out.contains(want), "{args:?}: {out}");
        assert!(!out.contains("Scanned"), "{args:?}: {out}");
    }
}

// ---------------------------------------------------------------------------
// uds read-did
// ---------------------------------------------------------------------------

#[test]
fn uds_read_did_reads_the_vin() {
    // Default binding (7E0/7E8) is the engine, which serves the VIN at 0xF190.
    let (ok, out) = cli(&["uds", "read-did", "F190", "--driver", "vcar"]);
    assert!(ok, "{out}");
    assert!(out.contains("0xF190"), "{out}");
    assert!(
        out.contains(DEMO_VIN),
        "ASCII rendering shows the VIN:\n{out}"
    );
}

#[test]
fn uds_read_did_multiple_and_json() {
    let (ok, out) = cli(&[
        "uds", "read-did", "0xF190", "F187", "--driver", "vcar", "--json",
    ]);
    assert!(ok, "{out}");
    let v: serde_json::Value = serde_json::from_str(out.trim()).expect("uds read-did --json");
    let arr = v.as_array().expect("array of DID results");
    assert_eq!(arr.len(), 2);
    assert_eq!(arr[0]["did"], "0xF190");
    assert_eq!(arr[0]["ok"], true);
    assert_eq!(arr[0]["ascii"], DEMO_VIN);
    assert!(
        arr[0]["raw"].as_str().unwrap().len() >= 2,
        "raw hex present"
    );
    assert_eq!(arr[1]["did"], "0xF187");
    assert_eq!(arr[1]["ok"], true);
}

#[test]
fn uds_read_did_unknown_did_is_reported_not_fatal() {
    // A DID the engine does not serve: the ECU answers requestOutOfRange, which
    // is reported per-DID without failing the command.
    let (ok, out) = cli(&["uds", "read-did", "ABCD", "--driver", "vcar"]);
    assert!(ok, "a negative response is not a CLI failure:\n{out}");
    assert!(out.contains("0xABCD"), "{out}");
}

#[test]
fn uds_read_did_rejects_a_bad_did() {
    let (ok, out) = cli(&["uds", "read-did", "ZZZZ", "--driver", "vcar"]);
    assert!(!ok, "a non-hex DID is refused: {out}");
    assert!(out.contains("invalid DID"), "{out}");
}
