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

## Owner decisions flagged (NOT changed by this work)

This work did **not** touch CI, release workflows or signing secrets. Two things
need the owner before the native frontend becomes the sole, auto-updating
("Latest") frontend:

1. **Version source of truth.** The native crate (`native/Cargo.toml`) has its
   own version line (`1.0.0-beta.1`), separate from the release/`tauri.conf.json`
   version that `latest.json` advertises. The updater compares the running
   native version against `latest.json.version`, so once native ships as the
   release, **`scripts/bump-version.sh` must also set `native/Cargo.toml`'s
   version** (and its `Cargo.lock`) in lockstep with the release tag. Until then,
   the version comparison is only meaningful for native builds whose version
   already equals the release version. Decision: add the native crate to
   `bump-version.sh` (and its `--check`) when native goes Latest.

2. **AppImage is the self-install target.** Self-replace requires running as an
   AppImage (`$APPIMAGE` set). The native frontend must be published as a Linux
   AppImage asset in the same release (the desktop AppImage job is the model).
   A non-AppImage build (distro package, `cargo run`) still checks and downloads,
   but points the user at the releases page to install by hand. Decision: add a
   native AppImage build + asset to the release workflow (pipeline change — left
   to the owner).

No signing-key change is needed or recommended: reuse
`TAURI_SIGNING_PRIVATE_KEY` and the existing public key.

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
