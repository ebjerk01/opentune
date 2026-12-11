# Diagnostics log

OpenTune keeps a small local log of what went wrong on your machine: crashes,
errors in the app window, commands that failed, and the steps of every start.
It is **on by default and stays on your computer**: the public OpenTune app
has no upload address and never sends it anywhere. It is there so that a bug
report can say exactly what happened.

A build that embeds OpenTune (a plugin build), or you yourself through an
environment variable, can configure an **upload** of a redacted copy; see
[Uploading diagnostics](#uploading-diagnostics) below.

## Where it lives

The file is `logs/opentune.log` in the app's storage directory (named after
the app id, `opentune-native` for the public app):

| OS | Path |
| --- | --- |
| Linux | `~/.local/share/opentune-native/logs/opentune.log` (or under `$XDG_DATA_HOME`) |
| macOS | `~/Library/Application Support/opentune-native/logs/opentune.log` |
| Windows | `%APPDATA%\opentune-native\data\logs\opentune.log` |

A plugin build that embeds OpenTune uses its own app id (`Branding::app_id`)
in place of `opentune-native`. (The removed Tauri desktop app kept its log
under `org.opentune.desktop`; an old log there is left untouched.)

Each file holds at most 1 MiB. When it is full it is renamed to
`opentune.log.1` (the older ones move up to `.2` … `.5`, and the oldest is
deleted), so the log never takes more than 6 MiB.

The **Diagnostics** view (Help group, every build) shows the recent records
of the log.

## Format

One JSON object per line:

```json
{"ts":"2026-11-19T15:04:05.123Z","level":"warn","src":"cmd","msg":"image_info failed: …","ctx":{"cmd":"image_info"}}
```

- `ts`: UTC time, RFC 3339 with milliseconds.
- `level`: `debug`, `info`, `warn` or `error`.
- `src`: where the record came from, e.g. `rust` (a crash, or a line of the
  Debug panel's session log) or `startup` (the session header). Logs written
  by the removed Tauri app also hold `js` (an error in its web view) and `cmd`
  (a failed command) records.
- `msg`: the message; `ctx` (optional): details such as the source location
  of a crash or a short stack.

Every start begins with a **session header** (`"src":"startup"`,
`"msg":"session start"`) with the app and core version, the build channel,
the OS and architecture (and the Linux distribution name) and the renderer
(`egui/wgpu`).

## What is recorded

- **Crashes** (Rust panics): the message, the source location and the thread;
  with `RUST_BACKTRACE=1` also the backtrace.
- **The session log** of the Debug panel (raw requests, adapter probes),
  line by line, after masking (below).
- **The session header** on every start (above).

Limits: a message is cut to 2,000 characters, each detail to 4,000.

## What is not recorded, and what is masked

Masking happens **before** a record is written, so the file never holds:

- **SecurityAccess seeds and keys.** In hex that is a SecurityAccess request
  (`27 …`) or its positive response (`67 …`), also behind an ISO-TP or
  KWP2000 header: everything after the sub-function becomes
  `<masked: N bytes>`, e.g. `67 01 <masked: 4 bytes>`. A hex value right after
  a `seed` or `key` label is masked the same way.
- **Long payloads.** Hex longer than 64 bytes keeps its first 16 bytes and its
  length: `<first 16 bytes> … <258 bytes>`.
- **File contents.** Nothing reads a flash image, a datalog, a definition or a
  CAN capture into the log.

The log can still contain things that identify your car or computer: a VIN or
a part number in a session-log exchange or an error message, and file paths
(which can include your user name). **Review the file before you share it.**

If the log cannot be written (no data directory, disk full, permissions), it
turns itself off for the rest of the session; the app carries on as normal.

## For plugin builds

An embedder can add its own records through the same write path,
`opentune_diag::diaglog::record(level, src, msg, ctx)`, which applies the
same masking and limits. The read-back API (`read_tail`, `read_since_session`,
`read_all`, `sessions`, `log_dir`) returns the records as structs.

## Uploading diagnostics

The public app has **no upload target**: `NativeConfig::diagnostics` is
`None`, so nothing is ever sent from a public build.

A plugin build can set `NativeConfig::diagnostics` to its own
`DiagnosticsSink` (`destination()` names where reports go; `submit(report)`
sends one and returns a reference). The **Diagnostics** view then offers a
manual, consent-based send: opt in, add a note, preview the **exact** redacted
payload, then Send. Nothing is sent automatically and nothing is sent without
that click. The sink decides the transport (HTTPS endpoint, token, …); keep a
real endpoint and token out of public source.

(The removed Tauri desktop app also had `OPENTUNE_DIAG_ENDPOINT` /
`OPENTUNE_DIAG_TOKEN` environment overrides and an automatic mode for plugin
builds; the native app has neither.)

### What is sent

One JSON document (`"schema": "opentune-diagnostics/1"`), at most **2 MiB**:

- `trigger` (`manual` from the native app), `created`, the build's
  `label` if it set one;
- `app`: version, core version, channel, OS, architecture, distribution,
  and the renderer (from the session header);
- `summary`: error / warning / panic counts of the session, the number of
  sessions and crashed sessions in the log, panels opened;
- `records`: records of the diagnostics log — for a manual send the current
  and the previous session, for a crash report the crashed session, for an
  error report the records since the last report (the newest are kept when
  the cap is reached; `omitted_records` says how many were dropped);
- `crash` (session and reason) for a crash report, and your `note`.

**Never sent, in any mode:** flash images, datalogs, definitions, CAN
captures, projects or any other file you opened. The upload reads nothing but
the diagnostics log.

### Redaction

The whole payload is redacted **before** the preview and **before** it is sent
(`opentune_core::redact`). Markers replace:

| What | Marker |
| --- | --- |
| VINs (also synthetic-looking ones, also as ASCII inside a hex dump, e.g. a `22 F190` response) | `<VIN>` |
| ECU / part numbers: VAG `03L 906 018 AJ`, Bosch `0 281 0xx xxx` and software `1037…`, Siemens / Continental `5WP…`, Mercedes `A xxx xxx xx xx` (also inside hex) | `<PART>` |
| labelled serial numbers (`S/N:`, `serial number`, …) | `<SERIAL>` |
| e-mail addresses | `<EMAIL>` |
| absolute paths (your home directory and user name with them) | `<PATH>/basename` |
| your user name and the computer's host name | `<USER>`, `<HOST>` |
| IPv4 / IPv6 addresses, MAC addresses | `<IP>`, `<MAC>` |
| SecurityAccess seeds and keys | `27 01 <masked: N bytes>` |
| hex payloads over 64 bytes | first 16 bytes `… <N bytes>` |
| the upload token and endpoint, should a message repeat them | `<SECRET>` |

Redaction is a heuristic: it errs on the side of removing too much. The
preview is there so you can check.

### Privacy

OpenTune itself collects nothing. What a plugin build does with the reports
it receives is up to whoever runs its sink; its destination is shown before
anything is sent.

### For plugin builds

```rust
use opentune_native::host::DiagnosticsSink;
use std::sync::Arc;

struct MySink; // your transport; keep the real endpoint/token out of public source
impl DiagnosticsSink for MySink {
    fn destination(&self) -> String { "diag.example.invalid".into() }
    fn submit(&self, report: &str) -> Result<String, String> {
        /* POST `report` to your endpoint */
        Ok("ticket-123".into())
    }
}

// NativeConfig { diagnostics: Some(Arc::new(MySink)), ..Default::default() }
```
