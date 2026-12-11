# Plugins (embedding hosts)

OpenTune's front ends are **plugin hosts**: a private build embeds the public
library, adds its own views, checksum algorithms, seed/key handlers or
commands, and every public feature keeps working unchanged inside it. A plugin
lives in its own repository and depends on this one by path or git; nothing
plugin-specific is ever added to this repo, and the public app has no
knowledge of any particular plugin.

There are two hosts:

- the **native desktop app** (`native/`, library `opentune_native`), below;
- the **command-line app** (`opentune_cli`), see [CLI host API](#cli-host-api).

> The Tauri desktop app (`desktop/`, library `opentune_desktop` with
> `DesktopConfig`, `extension_handler!` and UI overlay scripts) was removed
> after v0.8.0. Its plugin API went with it; a plugin built on it must move to
> the native host.

## Native desktop host

The native app is a library (`opentune_native`) plus a thin binary that calls
`opentune_native::run(NativeConfig::default())`. A plugin build calls
`run` with its own [`NativeConfig`](../native/src/host.rs):

```rust
use opentune_native::{host::*, NativeConfig};

fn main() -> eframe::Result {
    opentune_native::run(NativeConfig {
        branding: Branding { name: "My build".into(), pill: String::new(), app_id: "my-build".into() },
        channel: BuildChannel::new(BuildChannel::BENCH), // registers Tier::Bench views
        checksums: vec![my_checksums],                 // tried before the core algorithms
        seedkeys: vec![my_seedkeys],                   // empty in the public build
        views: vec![Box::new(MyView::default())],      // extra sidebar destinations
        ..Default::default()                           // adapter, seedkey_loader, diagnostics
    })
}
```

| `NativeConfig` field | Purpose |
|---|---|
| `branding` | Window title, app id and the build pill. |
| `channel` | `BuildChannel` (`stable`, `alpha` with `--features alpha`, `bench`, or any name). Bench-tier views and raw adapter access exist only on `alpha` / `bench`. |
| `checksums` | Extra `ChecksumResolver`s (`fn(&str) -> Option<Box<dyn ChecksumAlgo>>`), consulted before the public set. |
| `seedkeys` | `SeedKeyResolver`s by id, in order. OpenTune ships **no** seed/key algorithm; an ECU definition or service script names the id it needs, and views unlock with `Host::unlocker`. |
| `seedkey_loader` | The user's UnlockECU-format definitions (ids `unlockecu:<EcuName>`), honoured only on alpha / bench channels; see [SEEDKEY-LOADER.md](SEEDKEY-LOADER.md). |
| `views` | Extra `NativeView`s (`id`, `label`, `icon`, `group`, `tier`, `count`, `ui(ui, &mut Host)`). |
| `adapter` | The `AdapterAccess` the views run diagnostics through. |
| `diagnostics` | An optional `DiagnosticsSink`; `None` in the public build, which never uploads anything ([DIAGNOSTICS.md](DIAGNOSTICS.md)). |

A view gets everything through `Host`: the open image, definitions and
selection, theme tokens, background jobs with progress and cancel, file
dialogs, the vault, the adapter and its capabilities, the build channel and
the bundled data folders. [`native/README.md` → Embedding](../native/README.md#embedding-plugin-host)
describes `Host`, the seed/key loader, security access and diagnostics in
detail.

**Writes.** Plugin views that change a module go through the same typed
confirmation and backup gate as the built-in views: only `confirm_ecu` mints
the `Ack` a write needs and only the host's backup mints the backup receipt,
so no view can reach a write without both. There are deliberately no test
constructors for either outside the native crate.

## CLI host API

The CLI is a library too: `opentune_cli` (`crates/opentune-cli/src/lib.rs`),
whose `opentune` binary only calls `opentune_cli::run()`. A private front end
is a separate binary that calls `run_with(CliConfig)`: every public subcommand
works unchanged, and the front end adds its own subcommands, registry drivers,
checksum algorithms and seed-key handlers.

```toml
# front end's Cargo.toml
[dependencies]
opentune-cli = { path = "../opentune/crates/opentune-cli" }
opentune-core = { path = "../opentune/crates/opentune-core" }
opentune-checksum = { path = "../opentune/crates/opentune-checksum" }
clap = "4"
anyhow = "1"
```

```rust
// front end's src/main.rs
use clap::{Args, FromArgMatches};
use opentune_checksum::ChecksumAlgo;
use opentune_cli::{CliConfig, CliContext, ConnectArgs, ExtraCommand};
use opentune_core::protocol::seedkey::SeedKey;

/// Extra checksum ids, tried before the public set by `checksum verify|fix|attest`
/// and `recipe create|apply`.
fn my_checksums(id: &str) -> Option<Box<dyn ChecksumAlgo>> {
    match id {
        "my-algo" => Some(Box::new(my_algos::MyAlgo)),
        _ => None,
    }
}

/// Seed-key handlers for `--seedkey <id>` (info/read/flash/dump/identify/service).
fn my_seedkeys(id: &str) -> Option<Box<dyn SeedKey>> {
    match id {
        "my-unit" => Some(Box::new(my_keys::MyUnit)),
        _ => None,
    }
}

/// `my-tool bench-read --driver kkl --seedkey my-unit ...`
fn bench_read(m: &clap::ArgMatches, ctx: &CliContext) -> anyhow::Result<()> {
    let conn = ConnectArgs::from_arg_matches(m)?; // --driver/--port/--tx-id/--opt/...
    let mut drv = ctx.open_connect(&conn)?; // seed key attached before open
    // ... drv.read_memory(...), ctx.checksum("my-algo"), ...
    drv.close()?;
    Ok(())
}

fn main() -> std::process::ExitCode {
    opentune_cli::run_with(CliConfig {
        name: "my-tool",
        about: Some("OpenTune plus my bench tools".into()),
        seedkeys: vec![my_seedkeys],
        checksums: vec![my_checksums],
        drivers: vec![("my-adapter", "My adapter", my_adapter::make)], // fn() -> Box<dyn Interface>
        extra: vec![ExtraCommand {
            command: ConnectArgs::augment_args(
                clap::Command::new("bench-read").about("Read through my unlock"),
            ),
            run: bench_read,
        }],
    })
}
```

| Item | Purpose |
|---|---|
| `run()` / `run_with(CliConfig)` | Run the public CLI / the configured one on the process arguments; returns the `ExitCode`. |
| `run_from(cfg, args)` / `try_run_from(cfg, args)` | Same on explicit arguments, never exiting the process; `try_run_from` returns help/usage as a `clap::Error`, a silent exit as `ExitStatus`, other failures as the command's error (for tests). |
| `CliConfig` | `name` (help and `--version`, default `opentune`), `about`, `seedkeys`, `checksums`, `drivers` (`(id, description, fn() -> Box<dyn Interface>)`, listed after the public drivers), `extra` subcommands, `seedkey_loader` (`Option<seedkey_loader::LoaderConfig>`, default `None` = off; the `--seedkey-defs` / `--seedkey-provider` flags take precedence, see [SEEDKEY-LOADER.md](SEEDKEY-LOADER.md)). `Default` = the public CLI. |
| `SeedKeyResolver` / `ChecksumResolver` | `fn(&str) -> Option<Box<dyn SeedKey>>` / `fn(&str) -> Option<Box<dyn ChecksumAlgo>>`, the native host's shapes. Tried in order; checksum ids fall back to the public `opentune_checksum::get`. |
| `ExtraCommand { command, run }` | A `clap::Command` merged into the top-level tree and its `fn(&ArgMatches, &CliContext) -> anyhow::Result<()>`. A name or alias that collides with a core subcommand, `help` or another extra (or an extra driver id that repeats a public one) is refused at startup; `check_config` reports the same check. |
| `CliContext` | `registry()`, `checksum(id)` / `require_checksum(id)`, `seed_key(id)` / `require_seed_key(id)` (also `unlockecu:<name>` when a definitions loader is configured; `seedkey_loader()` returns it), `open_driver(driver, &ConnectConfig, seedkey)`, `open_connect(&ConnectArgs)`, `attach_seed_key(drv, driver, id)`, `plan_read(drv, driver, region)` (dry run through `Interface::plan_read_memory`; errors with "driver cannot plan" when the driver has none). |
| `ConnectArgs` | The public connection group, to flatten into extra commands: `--driver --seedkey`, the adapter flags `--port --baud --bus --tx-id --rx-id --opt KEY=VALUE` (repeatable), and `--file --base` for the mock. `config()` gives the `ConnectConfig` it opens with. |
| `command(cfg)` | The merged clap tree (e.g. to render help in tests). |
| `ExitStatus(n)` | Return `Err(ExitStatus(n).into())` to end with exit code `n` and no error message. |

`ConnectArgs::config` maps the adapter flags the way the desktop app's adapter
settings do: `--tx-id`/`--rx-id` (hex, `0x` optional, both or neither, default
7E0/7E8) set `ConnectConfig::tx_id`/`rx_id`; `--port`, `--baud` and `--bus`
become the `port`/`baud`/`bus` options; each `--opt KEY=VALUE` becomes an
option (e.g. `read_mode=upload`, `timeout_ms=5000` for `elm327obd`). It
refuses before any driver is made: a malformed or over-29-bit id, a 29-bit id
on `elm327obd` (11-bit only), only one of the two ids, a non-numeric baud, an
`--opt` without `=`, an option given twice, and `--opt` for a key a flag owns
(`port`, `baud`, `bus`, `file`, `base`, `tx_id`, `rx_id`). An extra command
that flattens `ConnectArgs` must not define these flag names itself.

`read --plan` and `dump --plan` open the driver and print the lines
`CliContext::plan_read` returns, sending nothing; a driver without a dry run
is an error ("driver cannot plan").

`--seedkey <id>` on `info`, `read`, `flash`, `dump` and `identify` resolves the
id through the context and hands it to the driver with `Interface::set_seed_key`
before the driver opens. An unknown id is an error before any driver is made;
a driver without an unlock step (`set_seed_key` returns `false`, e.g. `mock`)
is an error rather than a silently dropped key. On `service`, `--seedkey`
becomes the script runner's `KeyProvider` for its SecurityAccess steps.

Safety expectations for a CLI front end:

- **The embedder owns every algorithm it registers.** OpenTune ships no OEM
  seed/key algorithm; the only id the public build resolves is the simulator's
  test-only `udssim-test` (it unlocks nothing but the `udssim` driver), and an
  embedder's resolvers are tried first. Any other `--seedkey` fails in the
  public build; checksum algorithms the public set lacks come only from
  the embedder. Keep them in the embedder's own repository.
- Extra commands that write, start a routine or attempt security access follow
  the same rules as native plugin views: explicit target, explicit
  acknowledgement flag, backup before destructive writes, and the core flash
  orchestrator (`opentune_flashing::flash`) for writes rather than raw driver calls.
- A checksum resolver must refuse rather than guess, like the public engines:
  return `None` for an id it does not fully support.
- Core subcommands cannot be replaced or shadowed; add a new name instead.
