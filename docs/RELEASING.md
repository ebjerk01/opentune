# Releasing OpenTune

Releases are cut by pushing a tag. [`.github/workflows/release.yml`](../.github/workflows/release.yml)
builds the `opentune` CLI for every platform and the native (egui) desktop app's
Linux AppImage, signs the AppImage with the updater key, writes the updater
manifest and creates **one** GitHub release holding everything.

The Tauri desktop app (`desktop/`) was removed after v0.8.0; v0.8.0 is the last
release that carries its bundles. The native app is the only desktop frontend.

## Versions: one source of truth

```bash
scripts/bump-version.sh 0.4.0          # set every version field
scripts/bump-version.sh 0.4.0-alpha.1  # pre-release (see "Channels" below)
scripts/bump-version.sh --check        # all fields agree (CI, every push)
scripts/bump-version.sh --check v0.4.0 # ...and equal this tag (release CI)
```

It keeps these in step: `native/Cargo.toml`'s `[package] version` (the version
the in-app updater compares), `[workspace.package] version` in the root
`Cargo.toml` (inherited by every crate with `version.workspace = true`,
including the CLI), and the matching entries of `Cargo.lock` and
`native/Cargo.lock`. Crates that pin their own version, and the Android app,
are versioned separately. Build metadata (`+...`) is rejected because GitHub
rewrites `+` in asset names.

## Cutting a release

1. `scripts/bump-version.sh X.Y.Z`, move the `[Unreleased]` entries in
   [`CHANGELOG.md`](../CHANGELOG.md) into a `## [X.Y.Z] - YYYY-MM-DD` section
   (the release-scripts test fails if the current version has no section),
   commit, merge to `main`. The release notes include that section
   ([`scripts/changelog-section.py`](../scripts/changelog-section.py)).
2. `git tag -a vX.Y.Z -m "OpenTune X.Y.Z" && git push origin vX.Y.Z`.
3. The *Release* workflow runs:
   - **prepare** — tag = every version field; the updater endpoint in
     [`native/updater.json`](../native/updater.json) is this repository's
     `releases/latest/download/latest.json` and its pubkey is a valid minisign
     key; the `TAURI_SIGNING_PRIVATE_KEY` secret exists. Any failure stops the
     run before a build starts.
   - **cli** — `opentune-vX.Y.Z-<target>.tar.gz|zip` for Linux (ubuntu-22.04,
     glibc 2.35), Windows, macOS x86_64 and arm64.
   - **native** — `OpenTune-native-X.Y.Z-x86_64.AppImage`
     (`native/packaging/build-appimage.sh`) on ubuntu-22.04 (glibc 2.35
     baseline: an AppImage bundles its libraries but not glibc, so it runs on
     Debian 12+/Ubuntu 22.04+), signed with `tauri signer sign` (writes the
     `.sig`; the Tauri CLI is only used as the signer).
   - **publish** — [`scripts/make-latest-json.py`](../scripts/make-latest-json.py)
     verifies each `.sig` (Ed25519, key id must match the app's pubkey) and
     writes `latest.json` with the native AppImage as the Linux target
     (`linux-x86_64-appimage` and the default `linux-x86_64`); it refuses to
     write one without it. `SHA256SUMS.txt` covers every asset; `gh release
     create` makes a **draft** (set the repository variable
     `OPENTUNE_RELEASE_AUTO_PUBLISH=true` to publish directly). A re-run replaces
     a draft's assets but never touches a published release.
4. Review the draft (assets, notes, `latest.json` URLs point at
   `releases/download/vX.Y.Z/...` and the native AppImage), then publish it
   ("Set as the latest release"). From that moment installed Linux apps are
   offered the update.
5. Verify from an older build: start an installed older native AppImage →
   **Updates** → *Check for updates* → *Download and verify* → *Install and
   restart*. Quick server-side checks:

   ```sh
   curl -sL https://github.com/ebjerk01/opentune/releases/latest/download/latest.json | jq .version
   sha256sum -c SHA256SUMS.txt     # in a folder with the downloaded assets
   ```

### Dry run

Actions → *Release* → **Run workflow** (`workflow_dispatch`) runs the same
builds without signing, keeps the bundles as workflow artifacts and publishes
nothing. It needs no secrets.

### Platforms

| Platform | Built by the workflow | Updater key in `latest.json` |
| --- | --- | --- |
| Linux x86_64 native AppImage | yes | `linux-x86_64`, `linux-x86_64-appimage` |
| Windows x86_64 native zip | **no** — built by hand (`native/packaging/build-windows.sh`, llvm-mingw) and attached to the release | — |
| macOS native `.app` | **no** — `native/packaging/build-macos.sh` on a Mac, unsigned | — |
| CLI (Linux, Windows, macOS x86_64 + arm64) | yes | — |

The native self-updater is Linux/AppImage only, so there is no Windows or
macOS updater target. Installed **Tauri** desktop apps on Windows (NSIS/MSI)
and from the Linux `.deb` are no longer updated after v0.8.0: install the
native app by hand. Installed Tauri **AppImages** were moved to the native
AppImage by the v0.8.0 update.

## Channels: full releases vs pre-releases

The app's updater endpoint is
`https://github.com/ebjerk01/opentune/releases/latest/download/latest.json`.
GitHub's `releases/latest` skips drafts **and pre-releases**, so:

- `vX.Y.Z` → full release → offered to every installed app once published.
- `vX.Y.Z-alpha.N` (any `-` part) → GitHub pre-release → **never offered** by the
  updater; install by hand. Such a build still updates to the next full release.

While the project is in alpha, ship the alpha series as plain `v0.x.y` tags; the
workflow titles every `0.x` release "OpenTune v0.x.y (early alpha)". An opt-in
beta channel would need a second endpoint and is not implemented.

## Testing the release helpers

```bash
scripts/test-release-scripts.sh   # bump-version + latest.json generator; CI job `release scripts`
```

It uses only a public minisign test vector — never the project's key.

## The signing key

The updater only installs bundles signed by the private key matching the
`pubkey` in [`native/updater.json`](../native/updater.json) (key id
`C273EE936EDA2C76`, Ed25519 minisign — the same key the Tauri app trusted, so
no installed app had to change keys). The native app embeds the same pubkey
(`native/src/updater.rs`; a unit test keeps the two equal).

The private key exists and is held by the owner; it reaches CI only as the
repository secrets `TAURI_SIGNING_PRIVATE_KEY` (the key file's full text) and
`TAURI_SIGNING_PRIVATE_KEY_PASSWORD` (its password, if it has one), exported
only into the one signing step. Rules:

- The private key and its password are **never** committed, printed in logs,
  echoed, or embedded in any artifact. Only the **public** key is in the repo.
- A tag build without `TAURI_SIGNING_PRIVATE_KEY` fails in `prepare`: an
  unsigned release would strand every installed app on its current version.
- If the key is ever lost or leaked, rotate it: generate a new pair
  (`tauri signer generate`), update `native/updater.json` **and**
  `native/src/updater.rs`, and plan a transition — installed apps trust only the
  baked-in public key, so the release that introduces the new key must itself be
  signed with the old one.

Updater signing is not OS code signing (Authenticode, Apple Developer ID /
notarization) and makes no reproducible-build claim; see
[`CODE_SIGNING_POLICY.md`](../CODE_SIGNING_POLICY.md).
