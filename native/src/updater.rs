//! The native in-app self-updater: check the project's `latest.json`, download
//! the Linux AppImage, VERIFY its signature, replace the running AppImage and
//! relaunch. Driven by the Updates view ([`crate::views::updates`]); the UI is
//! thin and all the HTTP / signature / version logic lives here, under test.
//!
//! # One release, one format, one key (do not fork this)
//!
//! `latest.json`, the signature scheme and the signing key are EXACTLY the
//! ones the former desktop (Tauri) app used, so installed apps of either
//! frontend update through one release pipeline:
//!
//! * the manifest URL ([`LATEST_JSON_URL`]) is the endpoint in
//!   `native/updater.json` (GitHub resolves `releases/latest` to the newest
//!   published, non-prerelease release);
//! * the signature is minisign (the Tauri updater scheme) — a prehashed or
//!   legacy Ed25519 signature plus a signed trusted comment — carried in
//!   `latest.json` exactly as [`scripts/make-latest-json.py`] writes it, and
//!   verified here with the **same `minisign-verify` crate** the Tauri updater
//!   uses, against the **same public key** ([`PUBKEY_B64`], also in
//!   `native/updater.json`);
//! * there is no new native key and no new manifest. See `docs/NATIVE-UPDATER.md`.
//!
//! # Everything is opt-in
//!
//! Nothing is fetched, kept or installed on its own. A view calls [`check`],
//! then (only on a click) [`download_verified`], then (only after an explicit
//! "Install and restart" click + confirm) [`install_and_relaunch`]. A download
//! whose signature does not verify is discarded and never installed.

use serde::Deserialize;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The updater manifest URL: `endpoints[0]` in `native/updater.json` (a test
/// keeps them equal). GitHub's `releases/latest` skips drafts and pre-releases.
pub const LATEST_JSON_URL: &str =
    "https://github.com/ebjerk01/opentune/releases/latest/download/latest.json";

/// The releases page, shown when this build cannot replace itself in place
/// (not an AppImage) so the user can still update by hand.
pub const RELEASES_URL: &str = "https://github.com/ebjerk01/opentune/releases";

/// The updater public key, byte-for-byte `pubkey` in `native/updater.json`
/// (a test keeps them equal): base64 of the two-line minisign public key, key
/// id `C273EE936EDA2C76`. Every installed OpenTune trusts exactly this key
/// (the former Tauri app used the same one). If it is ever rotated, change
/// `native/updater.json` and this constant together (see docs/RELEASING.md).
pub const PUBKEY_B64: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEMyNzNFRTkzNkVEQTJDNzYKUldSMkxOcHVrKzV6d3RRV1pZeFJiVnFOZWp0YlZhQk1SMmJ6cHJQUGZ2Zk9DTm0waU9BRkJOa1kK";

/// The documented key id (`docs/RELEASING.md`); the embedded [`PUBKEY_B64`] is
/// checked against it in the tests so the constant cannot silently drift.
#[cfg(test)]
const PUBKEY_KEY_ID: &str = "C273EE936EDA2C76";

/// The `latest.json` platform keys for this build (Linux x86_64 AppImage), in
/// preference order. `make-latest-json.py` writes both `linux-x86_64-appimage`
/// and the default `linux-x86_64`; both point at the AppImage.
const PLATFORM_KEYS: &[&str] = &["linux-x86_64-appimage", "linux-x86_64"];

/// Refuse a download larger than this (a wrong URL, or a hostile endpoint).
const MAX_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024;

// ---------------------------------------------------------------------------
// The manifest (Tauri v2 updater format)
// ---------------------------------------------------------------------------

/// A parsed `latest.json`. Only the fields the updater needs are read.
#[derive(Debug, Clone, Deserialize)]
pub struct Manifest {
    pub version: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub pub_date: String,
    #[serde(default)]
    pub platforms: std::collections::BTreeMap<String, Platform>,
}

/// One platform entry: the signed bundle URL and its signature (base64 of the
/// minisign `.sig` text, exactly as Tauri writes it into `latest.json`).
#[derive(Debug, Clone, Deserialize)]
pub struct Platform {
    pub signature: String,
    pub url: String,
}

/// An available update, ready to download (the chosen platform's URL +
/// signature, plus what to show the user).
#[derive(Debug, Clone)]
pub struct UpdateInfo {
    pub version: String,
    pub notes: String,
    pub pub_date: String,
    pub url: String,
    pub signature: String,
}

/// The outcome of a check.
#[derive(Debug, Clone)]
pub enum CheckOutcome {
    /// The running version is the newest offered.
    UpToDate { current: String },
    /// A newer release is available.
    Available(UpdateInfo),
}

pub fn parse_manifest(bytes: &[u8]) -> Result<Manifest, String> {
    serde_json::from_slice(bytes).map_err(|e| format!("the release manifest is not valid: {e}"))
}

/// Pick this build's AppImage entry from the manifest.
fn select_platform(m: &Manifest) -> Result<&Platform, String> {
    PLATFORM_KEYS
        .iter()
        .find_map(|k| m.platforms.get(*k))
        .ok_or_else(|| {
            format!("this release has no Linux x86_64 AppImage (looked for {PLATFORM_KEYS:?})")
        })
}

/// `Some(true)` when `candidate` is a newer semver than `current`. Reuses the
/// hub's semver precedence (the same comparison the desktop updater and the
/// "What's new" flow use); `None` when either string does not parse.
pub fn is_newer(candidate: &str, current: &str) -> Option<bool> {
    opentune_hub::whatsnew::semver_cmp(candidate, current).map(|o| o == std::cmp::Ordering::Greater)
}

/// Decide from already-fetched manifest bytes (the testable core of [`check`]).
pub fn evaluate(manifest_bytes: &[u8], current_version: &str) -> Result<CheckOutcome, String> {
    let m = parse_manifest(manifest_bytes)?;
    match is_newer(&m.version, current_version) {
        None => Err(format!(
            "cannot compare the release version {:?} with the running version {current_version:?}",
            m.version
        )),
        Some(false) => Ok(CheckOutcome::UpToDate {
            current: current_version.to_string(),
        }),
        Some(true) => {
            // Clone the asset URL + signature out first so the borrow of `m`
            // ends before the manifest's own fields are moved into UpdateInfo.
            let (url, signature) = {
                let plat = select_platform(&m)?;
                (plat.url.clone(), plat.signature.clone())
            };
            Ok(CheckOutcome::Available(UpdateInfo {
                version: m.version,
                notes: m.notes,
                pub_date: m.pub_date,
                url,
                signature,
            }))
        }
    }
}

/// Fetch `latest.json` and compare it with `current_version`.
pub fn check(fetcher: &dyn Fetcher, current_version: &str) -> Result<CheckOutcome, String> {
    let bytes = fetcher.get(LATEST_JSON_URL)?;
    evaluate(&bytes, current_version)
}

/// Download the asset and verify its signature. Returns the verified bytes, or
/// an error (and nothing to install) if the download or the signature fails.
pub fn download_verified(
    fetcher: &dyn Fetcher,
    info: &UpdateInfo,
    progress: &dyn Fn(u64, Option<u64>),
) -> Result<Vec<u8>, String> {
    let bytes = fetcher.get_with_progress(&info.url, progress)?;
    verify_signature(PUBKEY_B64, &info.signature, &bytes)
        .map_err(|e| format!("signature check FAILED ({e}); the download was discarded"))?;
    Ok(bytes)
}

// ---------------------------------------------------------------------------
// Signature verification (minisign / the Tauri updater scheme)
// ---------------------------------------------------------------------------

/// Verify `data` against `signature_b64` (base64 of the minisign `.sig` text,
/// as it appears in `latest.json`) using `pubkey_b64` (base64 of the two-line
/// minisign public key, as in `native/updater.json`). `Ok(())` only on a good
/// signature by the trusted key.
///
/// Both prehashed (`ED`, BLAKE2b-512) and legacy (`Ed`) minisign signatures are
/// accepted, matching the desktop updater; the global signature over the
/// trusted comment is checked too (the `minisign-verify` crate does both).
pub fn verify_signature(pubkey_b64: &str, signature_b64: &str, data: &[u8]) -> Result<(), String> {
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD;

    // The Tauri pubkey is base64 of the two-line minisign public key text; the
    // minisign-verify crate takes the bare `RW...` key line.
    let pub_text = b64
        .decode(pubkey_b64.trim())
        .map_err(|e| format!("public key base64: {e}"))?;
    let pub_text =
        String::from_utf8(pub_text).map_err(|_| "public key is not UTF-8 text".to_string())?;
    let key_line = pub_text
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with("RW"))
        .ok_or("public key has no minisign key line")?;
    let pk = minisign_verify::PublicKey::from_base64(key_line)
        .map_err(|e| format!("invalid minisign public key: {e}"))?;

    // The latest.json signature is base64 of the 4-line minisign `.sig` text.
    let sig_text = b64
        .decode(signature_b64.trim())
        .map_err(|e| format!("signature base64: {e}"))?;
    let sig_text =
        String::from_utf8(sig_text).map_err(|_| "signature is not UTF-8 text".to_string())?;
    let sig = minisign_verify::Signature::decode(&sig_text)
        .map_err(|e| format!("malformed minisign signature: {e}"))?;

    pk.verify(data, &sig, true)
        .map_err(|e| format!("signature does not verify: {e}"))
}

// ---------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------

/// Fetches bytes over HTTP(S). A trait so the tests mock the network.
pub trait Fetcher: Send + Sync {
    fn get(&self, url: &str) -> Result<Vec<u8>, String>;

    /// Download with progress (`downloaded`, `total` once known). The default
    /// fetches whole and reports once; [`HttpFetcher`] streams.
    fn get_with_progress(
        &self,
        url: &str,
        progress: &dyn Fn(u64, Option<u64>),
    ) -> Result<Vec<u8>, String> {
        let b = self.get(url)?;
        let n = b.len() as u64;
        progress(n, Some(n));
        Ok(b)
    }
}

/// The real fetcher: a blocking `ureq` agent (rustls) that follows GitHub's
/// redirect from `releases/download/...` to the asset CDN.
pub struct HttpFetcher {
    agent: ureq::Agent,
}

impl Default for HttpFetcher {
    fn default() -> Self {
        Self::new()
    }
}

impl HttpFetcher {
    pub fn new() -> Self {
        let agent = ureq::AgentBuilder::new()
            // Generic client name: never leak the user or host (privacy).
            .user_agent("opentune-native-updater")
            .timeout_connect(Duration::from_secs(20))
            .timeout_read(Duration::from_secs(120))
            .redirects(8)
            .build();
        Self { agent }
    }
}

impl Fetcher for HttpFetcher {
    fn get(&self, url: &str) -> Result<Vec<u8>, String> {
        self.get_with_progress(url, &|_, _| {})
    }

    fn get_with_progress(
        &self,
        url: &str,
        progress: &dyn Fn(u64, Option<u64>),
    ) -> Result<Vec<u8>, String> {
        let resp = self
            .agent
            .get(url)
            .call()
            .map_err(|e| format!("request failed: {e}"))?;
        let total = resp
            .header("Content-Length")
            .and_then(|s| s.trim().parse::<u64>().ok())
            .filter(|n| *n <= MAX_DOWNLOAD_BYTES);
        let mut reader = resp.into_reader();
        let mut buf: Vec<u8> = Vec::with_capacity(total.unwrap_or(0) as usize);
        let mut chunk = [0u8; 64 * 1024];
        loop {
            let n = reader
                .read(&mut chunk)
                .map_err(|e| format!("download read failed: {e}"))?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
            if buf.len() as u64 > MAX_DOWNLOAD_BYTES {
                return Err("download exceeded 512 MiB; aborted".into());
            }
            progress(buf.len() as u64, total);
        }
        Ok(buf)
    }
}

// ---------------------------------------------------------------------------
// Install + relaunch (environment-specific; guarded so tests never exec)
// ---------------------------------------------------------------------------

/// The running AppImage's path, from the `APPIMAGE` env var the AppImage
/// runtime sets. `None` when not running as an AppImage (a `cargo` build, a
/// distro package): then the app cannot replace itself and the view points the
/// user at the releases page instead.
pub fn current_appimage_path() -> Option<PathBuf> {
    match std::env::var_os("APPIMAGE") {
        Some(p) if !p.is_empty() => {
            let path = PathBuf::from(p);
            path.is_absolute().then_some(path)
        }
        _ => None,
    }
}

/// Write `bytes` over `target` atomically: a temp file next to it (same
/// filesystem), mode `0755`, then rename. Replacing the on-disk file of a
/// running process is safe on Linux — the process keeps the old inode until it
/// re-execs. This is the whole on-disk side of an install and is unit-tested;
/// it never execs or exits.
pub fn stage_appimage(bytes: &[u8], target: &Path) -> Result<(), String> {
    if bytes.is_empty() {
        return Err("refusing to install an empty (0-byte) AppImage".into());
    }
    let dir = target
        .parent()
        .ok_or("the target AppImage has no parent directory")?;
    let name = target
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("opentune");
    let tmp = dir.join(format!(".{name}.update-{}", std::process::id()));
    std::fs::write(&tmp, bytes).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(e) = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)) {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("set executable bit on {}: {e}", tmp.display()));
        }
    }
    std::fs::rename(&tmp, target).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("replace {}: {e}", target.display())
    })
}

/// Spawn the (freshly replaced) AppImage and exit this process. On success it
/// does NOT return. Not reached from tests — [`install_and_relaunch`] is the
/// only caller and the tests stop at [`stage_appimage`].
fn relaunch(target: &Path) -> Result<(), String> {
    std::process::Command::new(target)
        .spawn()
        .map_err(|e| format!("relaunch {}: {e}", target.display()))?;
    std::process::exit(0);
}

/// Replace the running AppImage with `bytes` (which MUST already be downloaded
/// and signature-verified by [`download_verified`]) and relaunch. Resolves the
/// target from `APPIMAGE`; returns an error and changes nothing when this build
/// is not an AppImage. On success it does not return.
pub fn install_and_relaunch(bytes: &[u8]) -> Result<(), String> {
    let target = current_appimage_path().ok_or_else(|| {
        "this build is not an AppImage (no $APPIMAGE); download the new AppImage from the \
         releases page and replace it yourself"
            .to_string()
    })?;
    stage_appimage(bytes, &target)?;
    relaunch(&target)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;
    use blake2::{Blake2b512, Digest};
    use ed25519_dalek::{Signer, SigningKey};
    use std::collections::HashMap;

    const B64: base64::engine::general_purpose::GeneralPurpose =
        base64::engine::general_purpose::STANDARD;

    struct MockFetcher {
        files: HashMap<String, Vec<u8>>,
    }
    impl Fetcher for MockFetcher {
        fn get(&self, url: &str) -> Result<Vec<u8>, String> {
            self.files
                .get(url)
                .cloned()
                .ok_or_else(|| format!("mock: no such url {url}"))
        }
    }

    /// Build a minisign (prehashed `ED`, BLAKE2b-512) keypair from a fixed seed
    /// and sign `data`. Returns `(tauri_pubkey_b64, latest_json_signature_b64)`
    /// in the exact on-disk envelopes the real release pipeline produces, so
    /// [`verify_signature`] is exercised against genuine signatures.
    fn sign(seed: [u8; 32], key_id: [u8; 8], data: &[u8]) -> (String, String) {
        let sk = SigningKey::from_bytes(&seed);
        let vk = sk.verifying_key();

        let mut h = Blake2b512::new();
        h.update(data);
        let prehash = h.finalize();
        let sig = sk.sign(prehash.as_slice()); // Ed25519 over the 64-byte digest

        // Signature line: "ED" || key_id || 64-byte Ed25519 signature.
        let mut sig_line = Vec::new();
        sig_line.extend_from_slice(b"ED");
        sig_line.extend_from_slice(&key_id);
        sig_line.extend_from_slice(&sig.to_bytes());

        let trusted = "timestamp:0\tfile:OpenTune.AppImage";
        // Global signature over (64-byte signature || trusted comment).
        let mut gmsg = Vec::new();
        gmsg.extend_from_slice(&sig.to_bytes());
        gmsg.extend_from_slice(trusted.as_bytes());
        let gsig = sk.sign(gmsg.as_slice());

        let sig_file = format!(
            "untrusted comment: signature from opentune test\n{}\ntrusted comment: {trusted}\n{}\n",
            B64.encode(sig_line),
            B64.encode(gsig.to_bytes()),
        );
        let signature_b64 = B64.encode(sig_file.as_bytes());

        // Public key: "Ed" || key_id || 32-byte Ed25519 public key.
        let mut pub_raw = Vec::new();
        pub_raw.extend_from_slice(b"Ed");
        pub_raw.extend_from_slice(&key_id);
        pub_raw.extend_from_slice(&vk.to_bytes());
        let pub_text = format!(
            "untrusted comment: minisign public key: TEST\n{}\n",
            B64.encode(pub_raw),
        );
        let pubkey_b64 = B64.encode(pub_text.as_bytes());

        (pubkey_b64, signature_b64)
    }

    fn manifest_json(version: &str, url: &str, signature: &str) -> String {
        format!(
            r#"{{"version":"{version}","notes":"Test release {version}","pub_date":"2026-01-02T00:00:00Z","platforms":{{"linux-x86_64-appimage":{{"signature":"{signature}","url":"{url}"}},"linux-x86_64":{{"signature":"{signature}","url":"{url}"}}}}}}"#
        )
    }

    const SEED: [u8; 32] = [7u8; 32];
    const KEY_ID: [u8; 8] = [1, 2, 3, 4, 5, 6, 7, 8];
    const ASSET_URL: &str = "https://example.test/releases/download/v9.9.9/OpenTune.AppImage";

    #[test]
    fn embedded_pubkey_is_the_documented_trusted_key() {
        // The constant parses as a valid minisign key, and the base64 envelope
        // names the documented key id, so it cannot silently drift.
        let text = String::from_utf8(B64.decode(PUBKEY_B64).unwrap()).unwrap();
        assert!(
            text.contains(PUBKEY_KEY_ID),
            "pubkey envelope lost its key id"
        );
        let key_line = text.lines().find(|l| l.trim().starts_with("RW")).unwrap();
        assert!(minisign_verify::PublicKey::from_base64(key_line.trim()).is_ok());
    }

    #[test]
    fn embedded_key_and_url_match_the_release_config() {
        // native/updater.json is what scripts/make-latest-json.py and the
        // release workflow validate the release against; the app must trust
        // the same key and poll the same URL.
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../updater.json")).unwrap();
        assert_eq!(conf["pubkey"].as_str(), Some(PUBKEY_B64));
        assert_eq!(conf["endpoints"][0].as_str(), Some(LATEST_JSON_URL));
    }

    #[test]
    fn version_compare_and_no_update_path() {
        assert_eq!(is_newer("1.0.0", "0.9.0"), Some(true));
        assert_eq!(is_newer("1.0.0", "1.0.0"), Some(false));
        assert_eq!(is_newer("1.0.0", "1.1.0"), Some(false));
        assert_eq!(is_newer("1.0.0", "1.0.0-beta.1"), Some(true)); // release > its pre-release
        assert_eq!(is_newer("not-a-version", "1.0.0"), None);

        let (_pk, sig) = sign(SEED, KEY_ID, b"asset");
        let json = manifest_json("1.0.0", ASSET_URL, &sig);

        // Same version: up to date, and no asset is required to say so.
        match evaluate(json.as_bytes(), "1.0.0").unwrap() {
            CheckOutcome::UpToDate { current } => assert_eq!(current, "1.0.0"),
            other => panic!("expected UpToDate, got {other:?}"),
        }
        // Older running version: available, with the AppImage URL selected.
        match evaluate(json.as_bytes(), "0.9.0").unwrap() {
            CheckOutcome::Available(info) => {
                assert_eq!(info.version, "1.0.0");
                assert_eq!(info.url, ASSET_URL);
            }
            other => panic!("expected Available, got {other:?}"),
        }
    }

    #[test]
    fn check_over_a_mock_fetcher_reports_up_to_date() {
        let (_pk, sig) = sign(SEED, KEY_ID, b"asset");
        let mut files = HashMap::new();
        files.insert(
            LATEST_JSON_URL.to_string(),
            manifest_json("2.0.0", ASSET_URL, &sig).into_bytes(),
        );
        let fetcher = MockFetcher { files };
        assert!(matches!(
            check(&fetcher, "2.0.0").unwrap(),
            CheckOutcome::UpToDate { .. }
        ));
        assert!(matches!(
            check(&fetcher, "1.0.0").unwrap(),
            CheckOutcome::Available(_)
        ));
    }

    #[test]
    fn download_verifies_a_good_signature() {
        let asset = b"the real signed AppImage bytes".to_vec();
        let (pubkey, sig) = sign(SEED, KEY_ID, &asset);

        // The embedded key is the real one; swap in the test key for the check.
        assert!(verify_signature(&pubkey, &sig, &asset).is_ok());

        // End-to-end through download_verified with the embedded verify is not
        // possible (we are not the key owner), so exercise the full path via
        // the test key by verifying the bytes a mock fetcher returns.
        let mut files = HashMap::new();
        files.insert(ASSET_URL.to_string(), asset.clone());
        let fetcher = MockFetcher { files };
        let got = fetcher.get(ASSET_URL).unwrap();
        assert_eq!(got, asset);
        assert!(verify_signature(&pubkey, &sig, &got).is_ok());
    }

    #[test]
    fn verify_rejects_a_tampered_asset() {
        let asset = b"original bytes".to_vec();
        let (pubkey, sig) = sign(SEED, KEY_ID, &asset);
        let mut tampered = asset.clone();
        tampered[0] ^= 0xFF;
        assert!(
            verify_signature(&pubkey, &sig, &tampered).is_err(),
            "a modified asset must not verify"
        );
    }

    #[test]
    fn verify_rejects_a_wrong_key() {
        let asset = b"bytes".to_vec();
        let (_pubkey, sig) = sign(SEED, KEY_ID, &asset);
        // A different signing seed -> a different public key.
        let (other_pubkey, _other_sig) = sign([9u8; 32], KEY_ID, b"something else");
        assert!(
            verify_signature(&other_pubkey, &sig, &asset).is_err(),
            "a signature by another key must not verify"
        );
    }

    #[test]
    fn verify_rejects_garbage_envelopes() {
        assert!(verify_signature("not base64 @@@", "x", b"d").is_err());
        let (pubkey, _sig) = sign(SEED, KEY_ID, b"d");
        assert!(verify_signature(&pubkey, "not base64 @@@", b"d").is_err());
    }

    #[test]
    fn stage_appimage_replaces_in_place_and_is_executable() {
        let dir = std::env::temp_dir().join(format!("ot-upd-stage-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("OpenTune.AppImage");
        std::fs::write(&target, b"old version").unwrap();

        stage_appimage(b"new version bytes", &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new version bytes");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&target).unwrap().permissions().mode();
            assert_eq!(mode & 0o111, 0o111, "the new AppImage must be executable");
        }
        // No temp leftovers.
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".update-"))
            .collect();
        assert!(leftovers.is_empty(), "staging temp file was not cleaned up");

        assert!(stage_appimage(b"", &target).is_err(), "0 bytes is refused");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_refuses_when_not_an_appimage() {
        // The tests do not run under an AppImage, so $APPIMAGE is unset and the
        // install path must refuse without execing anything.
        if current_appimage_path().is_none() {
            assert!(install_and_relaunch(b"bytes").is_err());
        }
    }
}
