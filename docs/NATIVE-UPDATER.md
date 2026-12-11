# Native frontend self-updater — operator & owner note

The native (egui/eframe) frontend has an in-app self-updater, implemented in
[`native/src/updater.rs`](../native/src/updater.rs) with the UI card in
[`native/src/views/updates.rs`](../native/src/views/updates.rs) (the **Updates**
panel, Help group). It is the native counterpart of the desktop Tauri updater
([`desktop/UPDATER.md`](../desktop/UPDATER.md)) and is deliberately built so that
**one release pipeline serves both frontends**.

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

The native updater reuses the desktop updater's manifest, signature scheme and
key verbatim, so a release built by the existing pipeline
([`scripts/make-latest-json.py`](../scripts/make-latest-json.py)) updates both
frontends with no second artifact:

- **Manifest**: `latest.json` at
  `https://github.com/ebjerk01/opentune/releases/latest/download/latest.json` —
  the identical URL in `desktop/src-tauri/tauri.conf.json`. The native build
  reads the `linux-x86_64-appimage` (default `linux-x86_64`) platform entry.
- **Signature**: minisign (the Tauri updater scheme) — a prehashed or legacy
  Ed25519 signature plus the signed trusted comment, carried in `latest.json`
  exactly as the pipeline writes it. The native app verifies with the **same
  `minisign-verify` crate** the Tauri updater uses, so a bundle one frontend
  accepts the other accepts too.
- **Key**: the public key is byte-for-byte `plugins.updater.pubkey` from
  `tauri.conf.json` (key id **C273EE936EDA2C76**), embedded as
  `updater::PUBKEY_B64`. **No new native key was created** (the sensible default
  this task called for). A unit test asserts the embedded constant is the
  documented key so it cannot silently drift.

## Release-pipeline wiring (done) and the one remaining flip

The pipeline groundwork is now in place so the native frontend can become the
sole, auto-updating ("Latest") frontend with a single, deliberate switch:

1. **Version source of truth — done.** `scripts/bump-version.sh` now sets and
   `--check`s `native/Cargo.toml`'s `[package]` version and its `Cargo.lock`
   entries in lockstep with the release tag, exactly like the desktop crate.
   `native` and the release version therefore never drift (both are `0.8.0`
   as of v0.8.0), so the updater's version comparison is always meaningful.
   Note: the earlier native preview was the hand-installed pre-release
   `1.0.0-beta.1`, which semver ranks **above** `0.8.0`, so a native
   `1.0.0-beta.1` install is not offered 0.8.0 by its updater; reinstall it by
   hand from the release page (it then follows the normal 0.x line).

2. **AppImage built, signed and attached — done.** `release.yml` has a `native`
   job that builds the Linux AppImage (`native/packaging/build-appimage.sh`),
   signs it with the **same** `TAURI_SIGNING_PRIVATE_KEY` (`tauri signer sign`),
   and the `publish` job attaches it (`OpenTune-native-<version>-x86_64.AppImage`
   + `.sig`) as a downloadable, signature-verifiable release asset.

**The flip is done (Linux), as of v0.8.0.** The `publish` job runs
`make-latest-json.py --native-frontend`, so `latest.json`'s
`linux-x86_64-appimage` (and default `linux-x86_64`) point at the **native**
AppImage; the desktop (Tauri) AppImage is left a plain downloadable asset. On a
full release, installed apps auto-update their Linux frontend from Tauri to
native. The native app's car-facing panels stay tier-gated (Bench/alpha) until
vehicle-tested, so regular users get the tested offline tooling. **Windows and
macOS targets are unchanged** — the native self-updater is Linux/AppImage only.
`--native-frontend` is default-off, so dropping it reverts the Linux target to
the Tauri AppImage.

No signing-key change is needed or recommended: reuse
`TAURI_SIGNING_PRIVATE_KEY` and the existing public key for both frontends.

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
