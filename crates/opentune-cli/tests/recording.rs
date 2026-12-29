//! `--record`, `--driver replay` and `opentune recording`, end to end with
//! the virtual car: a command gives the same output from the file as from the
//! car.
use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

/// `(success, stdout, stderr)`
fn cli(args: &[&str]) -> (bool, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_opentune"))
        .current_dir(root())
        .args(args)
        .output()
        .expect("run opentune");
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (out.status.success(), text(&out.stdout), text(&out.stderr))
}

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let p = std::env::temp_dir().join(format!("ot-cli-rec-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
    fn file(&self, name: &str) -> String {
        self.0.join(name).to_str().unwrap().to_string()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const SCAN: &[&str] = &[
    "autoscan",
    "--modules",
    "packs/vcar-demo/modules/vcar-demo.json",
    "--timeout-ms",
    "100",
    "--json",
];
const OBD: &[&str] = &["obd", "info", "--json"];
const DID: &[&str] = &["uds", "read-did", "F190", "F187", "--json"];
/// The virtual car's VIN, and one that is not made up of zeros: sanitizing
/// would leave the first as it is.
const DEMO_VIN: &str = "TESTVCAR0D0000001";
const VIN: &str = "TESTVCAR0D0512345";

/// One file for the whole visit, played back in another order, then once
/// more from a sanitized copy.
#[test]
fn a_visit_is_recorded_replayed_and_sanitized() {
    let dir = Dir::new("visit");
    let rec = dir.file("visit.otrec");
    let mut want = Vec::new();
    for cmd in [SCAN, OBD, DID] {
        let args = [cmd, &["--driver", "vcar", "--record", &rec]].concat();
        let (ok, out, err) = cli(&args);
        assert!(ok, "{args:?}: {err}");
        assert!(err.contains("This recording is private"), "{err}");
        assert!(err.contains("Recorded "), "{err}");
        // The notices stay out of the command's own output.
        serde_json::from_str::<serde_json::Value>(&out).expect("pure JSON");
        want.push((cmd, out));
    }
    let play = |file: &str, cmd: &[&str]| {
        let args = [cmd, &["--driver", "replay", "--port", file]].concat();
        let (ok, out, err) = cli(&args);
        assert!(ok, "{args:?}: {err}");
        out
    };
    for (cmd, out) in want.iter().rev() {
        assert_eq!(&play(&rec, cmd), out, "{cmd:?}");
    }

    let hex = |s: &str| s.bytes().map(|b| format!("{b:02X}")).collect::<String>();
    let text = std::fs::read_to_string(&rec).unwrap();
    assert!(text.matches(&hex(DEMO_VIN)).count() >= 3);
    std::fs::write(&rec, text.replace(&hex(DEMO_VIN), &hex(VIN))).unwrap();
    assert!(play(&rec, OBD).contains(VIN));

    let (ok, info, _) = cli(&["recording", "info", &rec]);
    assert!(ok && info.contains("3 runs") && info.contains("Private"));
    assert!(info.contains("ISO-TP 7E0/7E8"), "{info}");
    assert!(!info.contains(VIN));
    let (ok, info, _) = cli(&["recording", "info", &rec, "--json"]);
    let info: serde_json::Value = serde_json::from_str(&info).unwrap();
    assert!(ok && info["runs"] == 3 && info["sanitized"] == false);

    let clean = dir.file("clean.otrec");
    let (ok, out, err) = cli(&["recording", "sanitize", &rec, &clean]);
    assert!(ok, "{err}");
    assert!(out.contains("VIN: ") && out.contains("cannot promise"));
    assert!(!out.contains(VIN), "{out}");
    let before = std::fs::read(&rec).unwrap();
    let (ok, _, err) = cli(&["recording", "sanitize", &rec, &rec]);
    assert!(!ok && err.contains("exists already"), "{err}");
    assert_eq!(std::fs::read(&rec).unwrap(), before);
    let new_vin = serde_json::from_str::<serde_json::Value>(&play(&clean, OBD)).unwrap();
    assert!(!new_vin.to_string().contains(VIN));
    // The rest of the car is the same.
    let scan = play(&clean, SCAN);
    let vin = &new_vin["ecus"][0]["info"]["vin"];
    let vin = vin.as_str().unwrap_or_else(|| panic!("{new_vin}"));
    assert_eq!(scan.replace(vin, DEMO_VIN), want[0].1);
}

/// What the replay driver cannot answer, it says; what could change a car, it
/// refuses.
#[test]
fn replay_makes_nothing_up_and_changes_nothing() {
    let dir = Dir::new("no");
    let rec = dir.file("one.otrec");
    let (ok, ..) = cli(&[DID, &["--driver", "vcar", "--record", &rec]].concat());
    assert!(ok);
    let (ok, out, err) = cli(&[
        "uds", "read-did", "F18A", "--driver", "replay", "--port", &rec,
    ]);
    let said = out + &err;
    assert!(said.contains("not in this recording"), "{ok}: {said}");
    // A command that takes any failure for a silent module: the gap is named.
    let (_, _, err) = cli(&["obd", "info", "--driver", "replay", "--port", &rec]);
    assert!(err.contains("nothing can be said about it"), "{err}");
    assert!(err.contains("the request 09 "), "{err}");
    let image = dir.file("image.bin");
    std::fs::write(&image, [0u8; 16]).unwrap();
    let (ok, out, err) = cli(&[
        "flash", "--driver", "replay", "--port", &rec, "--addr", "0x0", "--data", &image,
    ]);
    assert!(!ok, "{out}{err}");
    let (ok, _, err) = cli(&["info", "--driver", "replay", "--port", "/no/such.otrec"]);
    assert!(!ok && err.contains("/no/such.otrec"), "{err}");
    // Recording never writes into a file that is something else.
    let (ok, _, err) = cli(&[DID, &["--driver", "vcar", "--record", &image]].concat());
    assert!(!ok && err.contains("never overwrites"), "{err}");
    assert_eq!(std::fs::read(&image).unwrap(), [0u8; 16]);
}

/// The bytes a real Golf sent, through the engine command.
#[test]
fn the_golf_capture_gives_labelled_measuring_blocks() {
    let golf = "crates/drivers/replay/tests/fixtures/golf-edc16u34-idle.otrec";
    let (ok, out, err) = cli(&[
        "obd", "engine", "--driver", "replay", "--port", golf, "--groups", "1,3", "--json",
    ]);
    assert!(ok, "{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let text = v.to_string();
    assert!(text.contains("03G906021PL"), "{out}");
    assert!(
        text.contains("Engine speed") && text.contains("882"),
        "{out}"
    );
}
