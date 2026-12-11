# Native frontend self-updater — operator & owner note

The native (egui/eframe) frontend has an in-app self-updater, implemented in
[`native/src/updater.rs`](../native/src/updater.rs) with the UI card in
[`native/src/views/updates.rs`](../native/src/views/updates.rs) (the **Updates**
panel, Help group). It reuses the former Tauri desktop app's update format and
key, so installed apps of both frontends updated through one release pipeline,
and installed Tauri AppImages moved to the native app with the v0.8.0 update.
The Tauri app (`desktop/`) was removed after v0.8.0. Release mechanics and the
signing key: [`RELEASING.md`](RELEASING.md).

## What the app does (runtime flow)

All opt-in; nothing is fetched or installed on its own. The Updates panel drives:

| Step | Does |
| --- | --- |
| **Check for updates** | GETs the release `latest.json`, compares its `version` with the running native version, shows *available* (version + notes) or *up to date*, or an error (e.g. offline). No download. |
| **Download and verify** | Downloads the Linux AppImage asset and **verifies its minisign signature** against the published public key. A bad signature or a truncated download is discarded — nothing is kept. |
| **Install and restart** | Only after an explicit click **and** a confirm dialog: replaces the running AppImage on disk (atomic temp-write + rename, `0755`) and relaunches. |

Replacing the on-disk file of a running process is safe on Linux (the process
keeps the old inode until it re-execs). An install changes **only** the OpenTune
AppImage; opened flash images, `.otproj` projects and the vault are untouched.

## Same format, same key (do not fork)

The native updater reuses the former Tauri updater's manifest, signature scheme
and key verbatim, written by the release pipeline
([`scripts/make-latest-json.py`](../scripts/make-latest-json.py)):

- **Manifest**: `latest.json` at
  `https://github.com/ebjerk01/opentune/releases/latest/download/latest.json` —
  the endpoint in [`native/updater.json`](../native/updater.json). The native
  build reads the `linux-x86_64-appimage` (default `linux-x86_64`) platform entry.
- **Signature**: minisign (the Tauri updater scheme) — a prehashed or legacy
  Ed25519 signature plus the signed trusted comment, carried in `latest.json`
  exactly as the pipeline writes it. The native app verifies with the **same
  `minisign-verify` crate** the Tauri updater used.
- **Key**: the public key is byte-for-byte the `pubkey` in `native/updater.json`
  (the same key the Tauri app trusted, key id **C273EE936EDA2C76**), embedded as
  `updater::PUBKEY_B64`. **No new native key was created.** Unit tests assert the
  embedded constant is the documented key and equals `native/updater.json`, so
  it cannot silently drift.

## Release pipeline

- **Version.** `scripts/bump-version.sh` sets and `--check`s
  `native/Cargo.toml`'s `[package]` version (the reference version) and its
  `Cargo.lock` entries in lockstep with the release tag, so the updater's version
  comparison is always meaningful. Note: the earlier native preview was the
  hand-installed pre-release `1.0.0-beta.1`, which semver ranks **above**
  `0.8.0`, so a native `1.0.0-beta.1` install is not offered 0.8.0 or later 0.x
  releases by its updater; reinstall it by hand from the release page (it then
  follows the normal 0.x line).
- **Build + sign.** `release.yml`'s `native` job builds the Linux AppImage
  (`native/packaging/build-appimage.sh`) and signs it with
  `TAURI_SIGNING_PRIVATE_KEY` (`tauri signer sign`); the `publish` job attaches
  it (`OpenTune-native-<version>-x86_64.AppImage` + `.sig`).
- **Manifest.** `make-latest-json.py` makes the native AppImage the Linux target
  (`linux-x86_64-appimage` and the default `linux-x86_64`) and refuses to write
  `latest.json` without it. Since v0.8.0 (the flip) installed apps update their
  Linux frontend to native. The native app's car-facing panels stay tier-gated
  (Bench/alpha) until vehicle-tested. **There is no Windows or macOS updater
  target** — the native self-updater is Linux/AppImage only.

## What is tested vs environment-gated

- **Unit-tested** (`cargo test`, no network, no exec): manifest parse + AppImage
  selection, the version compare (newer / same / older / pre-release / unparsable
  → the no-update path), signature **accept** and **reject** (tampered asset and
  wrong key) against genuine synthesized minisign signatures, garbage-envelope
  rejection, the embedded-pubkey/key-id check, and the on-disk `stage_appimage`
  (atomic replace, executable bit, temp cleanup, 0-byte refusal).
- **Environment-gated** (implemented, not run in tests): the actual `exec` +
  `process::exit` relaunch, and resolving `$APPIMAGE`. `install_and_relaunch`
  refuses (changing nothing) when not an AppImage, which is what the test
  environment hits.
