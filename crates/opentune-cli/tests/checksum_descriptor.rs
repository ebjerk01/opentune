//! End to end: `checksum verify/fix/attest --algo file:PATH[#ID]` runs a
//! data-defined algorithm through the same CLI path as a built-in one.
use opentune_checksum::datadef;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn example(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/checksum-descriptors")
        .join(name)
        .canonicalize()
        .expect("example descriptor")
}

fn cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_opentune"))
        .args(args)
        .output()
        .expect("run opentune")
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

#[test]
fn cli_runs_a_descriptor_through_verify_fix_and_attest() {
    let dir = std::env::temp_dir().join(format!("ot-cli-desc-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();

    // A user descriptor (with-reference correction) derived from the example
    // layout, so `fix --reference` is exercised; the example itself never writes.
    let src = std::fs::read_to_string(example("example-crc16-xmodem-trailer.json")).unwrap();
    let user = src
        .replace("example-crc16-xmodem-trailer", "user-crc16-trailer")
        .replace(
            r#""validation": "example""#,
            r#""validation": "synthetic-tested""#,
        );
    let desc = dir.join("user.json");
    std::fs::write(&desc, &user).unwrap();
    let spec = format!("file:{}", desc.display());

    // A valid stock image.
    let mut stock: Vec<u8> = (0..0x8000u32).map(|i| (i * 13 + 7) as u8).collect();
    let c = datadef::crc(&stock[..0x7FFE], 16, 0x1021, 0, false, false, 0) as u16;
    stock[0x7FFE..].copy_from_slice(&c.to_be_bytes());
    let stock_path = dir.join("stock.bin");
    std::fs::write(&stock_path, &stock).unwrap();

    let out = cli(&[
        "checksum",
        "verify",
        "--algo",
        &spec,
        stock_path.to_str().unwrap(),
    ]);
    assert!(out.status.success(), "{}", text(&out));
    let t = text(&out);
    assert!(t.contains("image") && t.contains("OK"), "{t}");
    assert!(t.contains("consistent-only"), "never recognised: {t}");

    // An edited image: standalone fix refuses and leaves the file alone ...
    let mut edited = stock.clone();
    edited[0x100] ^= 0xFF;
    let edited_path = dir.join("edited.bin");
    std::fs::write(&edited_path, &edited).unwrap();
    let out = cli(&[
        "checksum",
        "fix",
        "--algo",
        &spec,
        edited_path.to_str().unwrap(),
    ]);
    assert!(!out.status.success(), "{}", text(&out));
    assert_eq!(std::fs::read(&edited_path).unwrap(), edited);
    // ... and the stock reference corrects it.
    let out = cli(&[
        "checksum",
        "fix",
        "--algo",
        &spec,
        "--reference",
        stock_path.to_str().unwrap(),
        edited_path.to_str().unwrap(),
    ]);
    assert!(out.status.success(), "{}", text(&out));
    let fixed = std::fs::read(&edited_path).unwrap();
    let want = datadef::crc(&fixed[..0x7FFE], 16, 0x1021, 0, false, false, 0) as u16;
    assert_eq!(fixed[0x7FFE..], want.to_be_bytes());

    // Attest works too.
    let out = cli(&[
        "checksum",
        "attest",
        "--algo",
        &spec,
        edited_path.to_str().unwrap(),
    ]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("\"satisfied\": true"), "{}", text(&out));

    // A broken descriptor reports why.
    let broken = dir.join("broken.json");
    std::fs::write(&broken, user.replace("\"0x1021\"", "\"0x1020\"")).unwrap();
    let out = cli(&[
        "checksum",
        "verify",
        "--algo",
        &format!("file:{}", broken.display()),
        stock_path.to_str().unwrap(),
    ]);
    assert!(!out.status.success());
    assert!(text(&out).contains("poly"), "{}", text(&out));

    // Multi-descriptor files need #ID.
    let sums = example("example-word-sums.json");
    let out = cli(&[
        "checksum",
        "verify",
        "--algo",
        &format!("file:{}", sums.display()),
        stock_path.to_str().unwrap(),
    ]);
    assert!(!out.status.success());
    assert!(text(&out).contains("#ID"), "{}", text(&out));

    std::fs::remove_dir_all(&dir).unwrap();
}

/// `checksum attest --algo file:` records the descriptor's SHA-256, and
/// `checksum recheck` refuses once the descriptor text (or the image) changed.
#[test]
fn attestation_binds_the_descriptor_digest_and_recheck_enforces_it() {
    let dir = std::env::temp_dir().join(format!("ot-cli-recheck-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = std::fs::read_to_string(example("example-crc16-xmodem-trailer.json")).unwrap();
    let desc = dir.join("desc.json");
    std::fs::write(&desc, &src).unwrap();
    let spec = format!("file:{}", desc.display());

    let mut img: Vec<u8> = (0..0x8000u32).map(|i| (i * 5 + 3) as u8).collect();
    let c = datadef::crc(&img[..0x7FFE], 16, 0x1021, 0, false, false, 0) as u16;
    img[0x7FFE..].copy_from_slice(&c.to_be_bytes());
    let img_path = dir.join("img.bin");
    std::fs::write(&img_path, &img).unwrap();
    let att_path = dir.join("att.json");

    let out = cli(&[
        "checksum",
        "attest",
        "--algo",
        &spec,
        img_path.to_str().unwrap(),
        "--out",
        att_path.to_str().unwrap(),
    ]);
    assert!(out.status.success(), "{}", text(&out));
    let att: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&att_path).unwrap()).unwrap();
    let want = opentune_core::hash::sha256_hex(src.as_bytes());
    assert_eq!(att["descriptor_sha256"], want.as_str());
    assert_eq!(att["satisfied"], true);

    let recheck = |extra: &[&str]| {
        let mut args = vec![
            "checksum",
            "recheck",
            "--attestation",
            att_path.to_str().unwrap(),
            img_path.to_str().unwrap(),
        ];
        args.extend_from_slice(extra);
        cli(&args)
    };
    let out = recheck(&[]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains(&want), "{}", text(&out));

    // A moved but identical descriptor is fine with --algo ...
    let moved = dir.join("moved.json");
    std::fs::write(&moved, &src).unwrap();
    let moved_spec = format!("file:{}", moved.display());
    let out = recheck(&["--algo", &moved_spec]);
    assert!(out.status.success(), "{}", text(&out));

    // ... an edited one is refused, even when the checksum result is unchanged.
    std::fs::write(&desc, src.replace("Worked example", "Edited example")).unwrap();
    let out = recheck(&[]);
    assert!(!out.status.success());
    assert!(text(&out).contains("descriptor changed"), "{}", text(&out));

    // Other bytes are refused too.
    std::fs::write(&desc, &src).unwrap();
    let mut other = img.clone();
    other[7] ^= 1;
    std::fs::write(&img_path, &other).unwrap();
    let out = recheck(&[]);
    assert!(!out.status.success());
    assert!(text(&out).contains("not the one"), "{}", text(&out));

    std::fs::remove_dir_all(&dir).unwrap();
}
